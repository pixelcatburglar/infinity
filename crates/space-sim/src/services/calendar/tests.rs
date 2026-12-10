//! Calendar RPC flows with current organization membership and real post-commit notices.
use crate::{client::Client, db::Db, services::tests::{fixture, organization_capture}};
use infinity_service::call::{Call, CallResult};
use marshal::Value;
use serde_json::json;

async fn rpc(client: &mut Client, service: &str, method: &str, args: &[Value], corporation: Option<i64>) -> CallResult {
    let kwargs = Value::None;
    let bind = corporation.map(Value::Int);
    crate::services::dispatch(client, &Call { request: None, service, method, args, kwargs: &kwargs, bound: bind.is_some(), bind_params: bind.as_ref() }).await
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE and external flock"]
async fn organization_calendar_tracks_current_membership() {
    crate::tests::init_config();
    let db = Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let ceo = fixture::create(&db).await.unwrap();
    let member = fixture::create(&db).await.unwrap();
    let corp = fixture::create_corporation(&db, ceo.character, 1).await.unwrap();
    fixture::assign_corporation(&db, ceo.character, corp, infinity_core::consts::ROLE_DIRECTOR).await.unwrap();
    fixture::assign_corporation(&db, member.character, corp, 0).await.unwrap();
    db.execute("UPDATE game.characters SET station_id=1 WHERE character_id=$1", &[&member.character]).await.unwrap();
    let alliance: i64 = db.query_one("INSERT INTO game.alliances (name,short_name,executor_corp_id,creator_corp_id,creator_char_id,created) VALUES ('calendar-' || nextval('game.alliances_alliance_id_seq')::text, 'CA' || currval('game.alliances_alliance_id_seq')::text,$1,$1,$2,1) RETURNING alliance_id", &[&corp, &ceo.character]).await.unwrap().get("alliance_id");
    db.execute("UPDATE game.corporations SET alliance_id=$2 WHERE corporation_id=$1", &[&corp, &alliance]).await.unwrap();
    let test_db = db.clone();
    let result = tokio::spawn(async move {
        let (mut manager, _manager_socket) = crate::services::tests::client(test_db.clone(), ceo.character).await;
        let (mut reader, _reader_socket) = crate::services::tests::client(test_db.clone(), member.character).await;
        fixture::organization_content(&test_db, &manager.sde, &manager.world).await;
        manager.session.apply(vec![("corpid", Value::Int(corp)), ("allianceid", Value::Int(alliance))]);
        reader.session.apply(vec![("corpid", Value::Int(corp)), ("allianceid", Value::Int(alliance)), ("stationid", Value::Int(1))]);
        let (tx, mut notices) = tokio::sync::mpsc::unbounded_channel();
        manager.world.register_pilot(member.character, tx);
        let (manager_tx, mut manager_notices) = tokio::sync::mpsc::unbounded_channel();
        manager.world.register_pilot(ceo.character, manager_tx);
        let manager_session = json!({"charid":ceo.character,"corpid":corp,"allianceid":alliance});
        let session = json!({"charid":member.character,"corpid":corp,"allianceid":alliance});
        // Fixed future FILETIME fixture: January 2030, avoiding wall-clock month boundaries.
        let when = 135_379_296_000_000_000_i64;
        let mut events = Vec::new();
        for (create, edit, owner) in [("CreateCorporationEvent", "EditCorporationEvent", corp), ("CreateAllianceEvent", "EditAllianceEvent", alliance)] {
            let args = [Value::Int(when), Value::Int(60), Value::unicode("Calendar fleet"), Value::unicode("Form up"), Value::Int(1)];
            let event = rpc(&mut manager, "calendarMgr", create, &args, None).await.unwrap().as_int().unwrap();
            events.push((event, owner));
            let (name, args) = notices.try_recv().unwrap();
            assert_eq!(name, "OnNewCalendarEvent");
            assert_eq!(args, vec![Value::Int(event), Value::Int(owner), Value::Int(when), Value::Int(60), Value::unicode("Calendar fleet"), Value::Int(1)]);
            let (name, args) = manager_notices.try_recv().unwrap();
            assert_eq!(name, "OnNewCalendarEvent");
            if owner == corp { organization_capture::record(create, "calendar-new", &Value::tuple(args), manager_session.clone(), json!({"fields":{"eventID":event,"ownerID":owner,"eventDateTime":when,"eventDuration":60,"eventTitle":"Calendar fleet","importance":1}}), Some((&name, ceo.character))); }
            let details = rpc(&mut reader, "calendarProxy", "GetEventDetails", &[Value::Int(event), Value::Int(owner)], None).await.unwrap();
            assert_eq!(infinity_service::values::value_field(&details, "eventText"), Some(&Value::unicode("Form up")));
            if owner == corp { organization_capture::record(create, "calendar-details", &details, session.clone(), json!({"eventID":event,"ownerID":owner,"fields":{"creatorID":ceo.character,"eventText":"Form up"}}), None); }
            let list = rpc(&mut reader, "calendarProxy", "GetEventList", &[Value::Int(1), Value::Int(2030)], None).await.unwrap();
            assert!(!list.items().unwrap()[0].items().unwrap().is_empty());
            let expected_rows: Vec<_> = events.iter().rev().map(|&(id, owner)| json!({
                "eventID":id,"ownerID":owner,"eventDuration":60,"importance":1,"isDeleted":false,
                "eventDateTime":if id == event { when } else { when + infinity_core::consts::FILETIME_HOUR },
                "eventTitle":if id == event { "Calendar fleet" } else { "Calendar fleet updated" },
            })).collect();
            if owner == corp { organization_capture::record(create, "calendar-list", &list, session.clone(), json!({"month":1,"year":2030,"rows":expected_rows}), None); }
            rpc(&mut reader, "calendarMgr", "SendEventResponse", &[Value::Int(event), Value::Int(owner), Value::Int(4)], None).await.unwrap();
            assert!(!rpc(&mut manager, "calendarMgr", "GetResponsesToEvent", &[Value::Int(event), Value::Int(owner)], None).await.unwrap().items().unwrap().is_empty());
            let edit_args = [Value::Int(event), Value::Int(when), Value::Int(when + infinity_core::consts::FILETIME_HOUR), Value::Int(60), Value::unicode("Calendar fleet updated"), Value::unicode("New form up"), Value::Int(1)];
            rpc(&mut manager, "calendarMgr", edit, &edit_args, None).await.unwrap();
            let (name, args) = notices.try_recv().unwrap();
            assert_eq!(name, "OnEditCalendarEvent");
            assert_eq!(args.len(), 7);
            let (name, args) = manager_notices.try_recv().unwrap();
            assert_eq!(name, "OnEditCalendarEvent");
            if owner == corp {
                organization_capture::record(create, "calendar-edit", &Value::tuple(args), manager_session.clone(), json!({"fields":{"eventID":event,"ownerID":owner,"eventDateTime":when + infinity_core::consts::FILETIME_HOUR,"eventDuration":60,"eventTitle":"Calendar fleet updated","importance":1}}), Some((&name, ceo.character)));
                rpc(&mut manager, "calendarMgr", "DeleteEvent", &[Value::Int(event), Value::Int(owner)], None).await.unwrap();
                let (name, args) = manager_notices.try_recv().unwrap();
                assert_eq!(name, "OnRemoveCalendarEvent");
                assert_eq!(args, vec![Value::Int(event), Value::Int(when + infinity_core::consts::FILETIME_HOUR), Value::Bool(true)]);
                organization_capture::record(create, "calendar-remove", &Value::tuple(args), manager_session.clone(), json!({"eventID":event,"eventDateTime":when + infinity_core::consts::FILETIME_HOUR,"isDeleted":true}), Some((&name, ceo.character)));
                let (name, _) = notices.try_recv().unwrap();
                assert_eq!(name, "OnRemoveCalendarEvent");
            }
        }
        // A real kick revokes both calendars even with an old cached session and saved answers.
        rpc(&mut manager, "corpRegistry", "KickOutMember", &[Value::Int(member.character)], Some(corp)).await.unwrap();
        assert_ne!(infinity_service::corporation::membership(&test_db, member.character).await.unwrap().0, corp);
        for (event, owner) in events {
            assert!(rpc(&mut reader, "calendarProxy", "GetEventDetails", &[Value::Int(event), Value::Int(owner)], None).await.is_err());
            assert!(rpc(&mut reader, "calendarMgr", "SendEventResponse", &[Value::Int(event), Value::Int(owner), Value::Int(4)], None).await.is_err());
            assert!(rpc(&mut reader, "calendarMgr", "GetResponsesToEvent", &[Value::Int(event), Value::Int(owner)], None).await.is_err());
            rpc(&mut manager, "calendarMgr", "DeleteEvent", &[Value::Int(event), Value::Int(owner)], None).await.unwrap();
        }
        assert!(rpc(&mut reader, "calendarMgr", "GetResponsesForCharacter", &[], None).await.unwrap().items().unwrap().is_empty());
        assert!(rpc(&mut reader, "calendarProxy", "GetEventList", &[Value::Int(1), Value::Int(2030)], None).await.unwrap().items().unwrap()[0].items().unwrap().is_empty());
    }).await;
    db.execute("DELETE FROM game.calendar_events WHERE creator_id=$1", &[&ceo.character]).await.unwrap();
    db.execute("UPDATE game.corporations SET alliance_id=NULL WHERE corporation_id=$1", &[&corp]).await.unwrap();
    db.execute("DELETE FROM game.alliances WHERE alliance_id=$1", &[&alliance]).await.unwrap();
    fixture::cleanup_corporation(&db, corp, &[ceo.character, member.character], 0).await.unwrap();
    fixture::cleanup(&db, ceo).await.unwrap();
    fixture::cleanup(&db, member).await.unwrap();
    result.unwrap();
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE and external flock"]
async fn personal_calendar_invitation_remains_usable() {
    crate::tests::init_config();
    let db = Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let owner = fixture::create(&db).await.unwrap();
    let guest = fixture::create(&db).await.unwrap();
    let (mut author, _a) = crate::services::tests::client(db.clone(), owner.character).await;
    let (mut invited, _b) = crate::services::tests::client(db.clone(), guest.character).await;
    let (tx, mut notices) = tokio::sync::mpsc::unbounded_channel();
    author.world.register_pilot(guest.character, tx);
    let when = infinity_core::time::filetime_now();
    let args = [Value::Int(when), Value::Int(60), Value::unicode("Meet"), Value::unicode("At station"), Value::Int(0), Value::list([Value::Int(guest.character)])];
    let event = rpc(&mut author, "calendarMgr", "CreatePersonalEvent", &args, None).await.unwrap().as_int().unwrap();
    let (new_name, _) = notices.try_recv().unwrap();
    assert_eq!(new_name, "OnNewCalendarEvent");
    rpc(&mut invited, "calendarProxy", "GetEventDetails", &[Value::Int(event), Value::Int(owner.character)], None).await.unwrap();
    rpc(&mut invited, "calendarMgr", "SendEventResponse", &[Value::Int(event), Value::Int(owner.character), Value::Int(4)], None).await.unwrap();
    rpc(&mut author, "calendarMgr", "DeleteEvent", &[Value::Int(event), Value::Int(owner.character)], None).await.unwrap();
    let (name, args) = notices.try_recv().unwrap();
    assert_eq!(name, "OnRemoveCalendarEvent");
    assert_eq!(args, vec![Value::Int(event), Value::Int(when), Value::Bool(true)]);
    assert!(rpc(&mut invited, "calendarMgr", "SendEventResponse", &[Value::Int(event), Value::Int(owner.character), Value::Int(4)], None).await.is_err());
    db.execute("DELETE FROM game.calendar_events WHERE event_id=$1", &[&event]).await.unwrap();
    fixture::cleanup(&db, owner).await.unwrap();
    fixture::cleanup(&db, guest).await.unwrap();
}
