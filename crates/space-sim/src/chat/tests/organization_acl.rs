//! Real organization ACL stanzas, current membership and personal restrictions.
use super::{fixture, socket::{open, presence, read_until, iq_request, Tasks}};
use crate::{chat::Hub, db::Db, space::World};
use infinity_service::call::Call;
use infinity_storage::dao::chat_channels as dao;
use marshal::Value;
use std::sync::Arc;
use tokio::{io::AsyncWriteExt, net::TcpListener};

fn affiliation_query(id: i64, kind: &str, affiliation: &str) -> String {
    format!("<query xmlns='http://jabber.org/protocol/muc#admin'><item jid='{id}@chat.test' affiliation='{affiliation}'><reason>{kind}</reason></item></query>")
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL and external listener flock"]
async fn organization_subject_stanzas_follow_membership_and_personal_restrictions() {
    crate::tests::init_config();
    let db = Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let owner = fixture::create(&db).await;
    let guest = fixture::create(&db).await;
    let (corp, alliance) = fixture::organization(&db, owner.id).await;
    // CEO authority requires the persisted director bit, not just ceo_id.
    db.execute("UPDATE game.characters SET corp_roles=$1 WHERE character_id=$2", &[&infinity_core::consts::ROLE_DIRECTOR, &owner.id]).await.unwrap();
    // Ordinary initial membership and a docked, roleless member are fixture setup.
    db.execute("UPDATE game.characters SET corporation_id=$1,station_id=1 WHERE character_id=$2", &[&corp, &guest.id]).await.unwrap();
    let test_db = db.clone();
    let result = tokio::spawn(async move {
        let sde = Arc::new(crate::sde::load(&test_db).await.unwrap());
        let world = World::new(test_db.clone(), sde.clone(), 1);
        crate::services::tests::fixture::organization_content(&test_db, &sde, &world).await;
        let hub = Hub::new("chat.test", test_db.clone(), world.clone());
        let (mut owner_client, _owner_peer) = fixture::client(test_db.clone(), sde.clone(), world.clone(), hub.clone()).await;
        let (mut guest_client, _guest_peer) = fixture::client(test_db.clone(), sde, world, hub.clone()).await;
        owner_client.change_session(vec![("charid", Value::Int(owner.id)), ("corpid", Value::Int(corp)), ("allianceid", Value::Int(alliance)), ("corprole", Value::Int(infinity_core::consts::ROLE_DIRECTOR))]);
        guest_client.change_session(vec![("charid", Value::Int(guest.id)), ("corpid", Value::Int(corp)), ("allianceid", Value::Int(alliance)), ("stationid", Value::Int(1))]);
        let channel = dao::create_player(&test_db, owner.id, &format!("Organization ACL {}", owner.id)).await.unwrap();
        let room = format!("{}@conference.chat.test", channel.name);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut tasks = Tasks(Vec::new());
        let mut a = open(&listener, &hub, &mut tasks, owner.id).await;
        let mut b = open(&listener, &hub, &mut tasks, guest.id).await;
        assert!(presence(&mut a, &room, owner.id, "owner").await.contains("code='110'"));
        read_until(&mut a, "</message>").await;
        let capture_dir = std::env::var_os("ORGANIZATION_SOCIAL_CAPTURE_DIR").map(std::path::PathBuf::from);
        if let Some(dir) = &capture_dir { std::fs::create_dir_all(dir).unwrap(); }
        for (id, kind) in [(corp, "corporation"), (alliance, "alliance")] {
            let query = affiliation_query(id, kind, "member");
            assert!(iq_request(&mut a, kind, &room, "set", &query).await.contains("type='result'"));
            if let Some(dir) = &capture_dir {
                // This is the test's sent query, not a captured native client request.
                std::fs::write(dir.join(format!("chat-organization-set-{kind}.xml")), &query).unwrap();
            }
        }
        let list = iq_request(&mut a, "subjects", &room, "get", "<query xmlns='http://jabber.org/protocol/muc#admin'><item affiliation='member'/></query>").await;
        assert!(list.contains(&format!("jid='{corp}@chat.test'")) && list.contains("<reason>corporation</reason>"), "{list}");
        assert!(list.contains(&format!("jid='{alliance}@chat.test'")) && list.contains("<reason>alliance</reason>"), "{list}");
        assert!(!list.contains(&format!("jid='{}@chat.test'", guest.id)), "membership must not be expanded: {list}");
        if let Some(dir) = &capture_dir {
            std::fs::write(dir.join("chat-organization-affiliations.xml"), &list).unwrap();
            let facts = serde_json::json!({
                "room_jid": room, "host": "chat.test", "owner_id": owner.id,
                "character_id": guest.id, "corporation_id": corp, "alliance_id": alliance,
                "affiliation": "member"
            });
            std::fs::write(dir.join("chat-organization-affiliations.json"), serde_json::to_vec_pretty(&facts).unwrap()).unwrap();
        }
        assert!(presence(&mut b, &room, guest.id, "join").await.contains("affiliation='member'"));
        read_until(&mut b, "</message>").await;
        b.write_all(format!("<message to='{room}' type='groupchat'><body>organization speech</body></message>").as_bytes()).await.unwrap();
        assert!(read_until(&mut b, "</message>").await.contains("organization speech"));

        let mute = format!("<query xmlns='http://jabber.org/protocol/muc#admin'><item jid='{}@chat.test' role='visitor'/></query>", guest.id);
        assert!(iq_request(&mut a, "mute", &room, "set", &mute).await.contains("type='result'"));
        let expiry = format!("<query xmlns='urn:xmpp:expiring_record' room='{room}' jid='{}@chat.test' category='mute' action='set' duration='3600'/>", guest.id);
        assert!(iq_request(&mut a, "temporary", "chat.test", "set", &expiry).await.contains("type='result'"));
        assert!(iq_request(&mut a, "promote", &room, "set", &affiliation_query(corp, "corporation", "admin")).await.contains("type='result'"));
        b.write_all(format!("<message to='{room}' type='groupchat'><body>muted speech</body></message>").as_bytes()).await.unwrap();
        assert!(read_until(&mut b, "</message>").await.contains("type='error'"));
        assert!(iq_request(&mut a, "no-owner", &room, "set", &affiliation_query(corp, "corporation", "owner")).await.contains("type='error'"));
        assert!(iq_request(&mut a, "demote", &room, "set", &affiliation_query(corp, "corporation", "member")).await.contains("type='result'"));
        assert!(iq_request(&mut a, "ban", &room, "set", &affiliation_query(guest.id, "character", "outcast")).await.contains("type='result'"));
        assert!(presence(&mut b, &room, guest.id, "banned").await.contains("type='error'"));
        assert!(iq_request(&mut a, "unban", &room, "set", &affiliation_query(guest.id, "character", "none")).await.contains("type='result'"));
        let unmute = format!("<query xmlns='urn:xmpp:expiring_record' room='{room}' jid='{}@chat.test' category='mute' action='delete'/>", guest.id);
        assert!(iq_request(&mut a, "unmute", "chat.test", "set", &unmute).await.contains("type='result'"));
        assert!(presence(&mut b, &room, guest.id, "rejoin").await.contains("code='110'"));
        read_until(&mut b, "</message>").await;
        // Removing one rule preserves access via the other current organization.
        assert!(iq_request(&mut a, "remove-corp", &room, "set", &affiliation_query(corp, "corporation", "none")).await.contains("type='result'"));
        b.write_all(format!("<message to='{room}' type='groupchat'><body>alliance speech</body></message>").as_bytes()).await.unwrap();
        assert!(read_until(&mut b, "</message>").await.contains("alliance speech"));

        // A real corporation exit changes durable membership, not just a forged session.
        let kwargs = Value::Dict(Vec::new());
        let binding = Value::Int(corp);
        let args = [Value::Int(guest.id)];
        let call = Call { request: None, service: "corpRegistry", method: "KickOutMember", args: &args, kwargs: &kwargs, bound: true, bind_params: Some(&binding) };
        crate::services::corps::dispatch(&mut owner_client, &call).await.unwrap().unwrap();
        // Speech must fail even before the game notification updates this session.
        b.write_all(format!("<message to='{room}' type='groupchat'><body>former member</body></message>").as_bytes()).await.unwrap();
        assert!(read_until(&mut b, "</message>").await.contains("type='error'"));
        let current = infinity_storage::dao::characters::members::organization(&test_db, guest.id).await.unwrap().unwrap();
        assert_ne!(current.corporation_id, corp);
        guest_client.change_session(vec![("corpid", Value::Int(current.corporation_id)), ("allianceid", Value::None)]);
        let removed = read_until(&mut b, "</presence>").await;
        assert!(removed.contains("type='unavailable'"), "{removed}");
        assert!(presence(&mut b, &room, guest.id, "former").await.contains("type='error'"));
        assert_eq!(dao::get(&test_db, &channel.name).await.unwrap().unwrap().owner_id, owner.id);
        crate::services::chat::authority::destroy(&test_db, &hub, &hub.world.online_session(owner.id).unwrap(), &channel.name).await.unwrap();
    }).await;
    db.execute("DELETE FROM game.employment_history WHERE char_id=$1", &[&guest.id]).await.unwrap();
    fixture::cleanup_organization(&db, corp, alliance).await;
    fixture::cleanup(&db, &[owner, guest]).await;
    result.unwrap();
}
