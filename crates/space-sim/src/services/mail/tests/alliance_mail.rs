//! Alliance mail, live authorization and historical inbox player flows.
use super::*;
use infinity_core::consts::ROLE_DIRECTOR;
use serde_json::json;
use crate::services::tests;

async fn restriction(client: &mut Client, corp: i64, value: bool) -> Result<Value, CallError> {
    let binding = Value::Int(corp);
    let args = [Value::Bool(value)];
    crate::services::dispatch(client, &Call { request: None, service: "corpRegistry", method: "RegisterNewCorpMailRestrictionSettings", args: &args, kwargs: &Value::None, bound: true, bind_params: Some(&binding) }).await
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL and external flock"]
async fn alliance_mail_and_corporation_restrictions_follow_live_authority() {
    crate::tests::init_config();
    let db = Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let owner = fixture::create(&db).await.unwrap();
    let guest = fixture::create(&db).await.unwrap();
    let (corp, other, alliance) = crate::dao::mailing_lists::tests::organizations(&db, owner.character).await.unwrap();
    fixture::assign_corporation(&db, owner.character, corp, ROLE_DIRECTOR).await.unwrap();
    fixture::assign_corporation(&db, guest.character, corp, 0).await.unwrap();
    let test_db = db.clone();
    let result = tokio::spawn(async move {
        let (mut a, _a) = crate::services::tests::client(test_db.clone(), owner.character).await;
        let (mut b, _b) = crate::services::tests::client(test_db.clone(), guest.character).await;
        a.session.apply(vec![("corpid", Value::Int(corp)), ("allianceid", Value::Int(alliance))]);
        b.session.apply(vec![("corpid", Value::Int(corp)), ("allianceid", Value::Int(alliance))]);
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        a.world.register_pilot(guest.character, tx);
        let send = |organization, explicit: &[i64]| [batch(explicit), Value::None, Value::Int(organization), Value::unicode("\u{7ec4}\u{7ec7}\u{90ae}\u{4ef6}"), Value::unicode("\u{4fdd}\u{7559}\u{6b63}\u{6587}"), Value::Int(0), Value::Int(0)];
        let id = rpc(&mut a, "mailMgr", "SendMail", &send(alliance, &[guest.character, guest.character])).await.unwrap().as_int().unwrap();
        let rows = infinity_storage::dao::mail::statuses(&test_db, guest.character).await.unwrap();
        assert_eq!(rows.iter().filter(|r| r.message_id == id).count(), 1);
        assert_eq!(rows.iter().find(|r| r.message_id == id).unwrap().label_mask, 9);
        let events: Vec<_> = std::iter::from_fn(|| rx.try_recv().ok()).collect();
        let (event, args) = events.iter().find(|(event, _)| event == "OnMailSent").unwrap();
        assert_eq!(events.iter().filter(|(event, _)| event == "OnMailSent").count(), 1);
        tests::organization_capture::record("alliance-mail", "mail-event", &Value::tuple(args.clone()), json!({"charid":guest.character,"corpid":corp,"allianceid":alliance}), json!({"fields":{"messageID":id,"senderID":owner.character,"toCorpOrAllianceID":alliance,"subject":"\u{7ec4}\u{7ec7}\u{90ae}\u{4ef6}","labelMask":9}}), Some((event, guest.character)));
        // A member of the executor corporation still needs current communications authority.
        assert!(rpc(&mut b, "mailMgr", "SendMail", &send(alliance, &[])).await.is_err());
        rpc(&mut b, "mailMgr", "SendMail", &send(corp, &[])).await.unwrap();
        restriction(&mut a, corp, true).await.unwrap();
        let before = infinity_storage::dao::mail::statuses(&test_db, guest.character).await.unwrap().len();
        assert!(rpc(&mut b, "mailMgr", "SendMail", &send(corp, &[])).await.is_err());
        assert_eq!(infinity_storage::dao::mail::statuses(&test_db, guest.character).await.unwrap().len(), before);
        let personal = [batch(&[owner.character]), Value::None, Value::None, Value::unicode("\u{79c1}\u{4fe1}"), Value::unicode("\u{6b63}\u{6587}"), Value::Int(0), Value::Int(0)];
        rpc(&mut b, "mailMgr", "SendMail", &personal).await.unwrap();
        fixture::assign_corporation(&test_db, guest.character, corp, infinity_social::orgs::ROLE_CHAT_MANAGER).await.unwrap();
        rpc(&mut b, "mailMgr", "SendMail", &send(corp, &[])).await.unwrap();
        rpc(&mut b, "mailMgr", "SendMail", &send(alliance, &[])).await.unwrap();
        fixture::assign_corporation(&test_db, guest.character, other, 0).await.unwrap();
        assert!(rpc(&mut b, "mailMgr", "SendMail", &send(corp, &[])).await.is_err());
        assert!(rpc(&mut b, "mailMgr", "SendMail", &send(alliance, &[])).await.is_err());
        let (mut reconnected, _peer) = crate::services::tests::client(test_db.clone(), guest.character).await;
        reconnected.session.apply(vec![("corpid", Value::Int(other)), ("allianceid", Value::None)]);
        let header = rpc(&mut reconnected, "mailMgr", "SyncMail", &[Value::Int(0), Value::Int(0)]).await.unwrap();
        tests::organization_capture::record("alliance-mail", "mail-header", &header, json!({"charid":guest.character,"corpid":other,"allianceid":null}), json!({"messageID":id,"fields":{"senderID":owner.character,"toCorpOrAllianceID":alliance,"subject":"\u{7ec4}\u{7ec7}\u{90ae}\u{4ef6}"}}), None);
        let body = rpc(&mut reconnected, "mailMgr", "GetBody", &[Value::Int(id), Value::Bool(false)]).await.unwrap();
        assert!(matches!(body, Value::Bytes(_)));
        let header_rows = infinity_storage::dao::mail::headers(&test_db, guest.character, &vec![id]).await.unwrap();
        assert_eq!(header_rows[0].to_corp_or_alliance_id, Some(alliance));
    }).await;
    for f in [owner, guest] { fixture::assign_corporation(&db, f.character, 1, 0).await.unwrap(); }
    crate::dao::mailing_lists::tests::cleanup(&db, owner.character, &[owner.character, guest.character]).await.unwrap();
    crate::dao::mailing_lists::tests::cleanup(&db, guest.character, &[owner.character, guest.character]).await.unwrap();
    crate::dao::mailing_lists::tests::delete_organizations(&db, corp, other, alliance).await.unwrap();
    for f in [owner, guest] { fixture::cleanup(&db, f).await.unwrap(); }
    result.unwrap();
}
