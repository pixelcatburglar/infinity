//! Real paid mailing-list flows and an independently frozen root-dispatch capture.
use super::*;
use infinity_core::{consts::wallets::REF_PLAYER_DONATION, isk::IskAmount};
use infinity_economy::wallets;
use infinity_storage::dao::wallets::{characters, journal::{self as ledger, Period}};
use infinity_service::values::value_field;
use serde_json::{json, Value as Json};
use crate::services::tests::{self, journal::{self, Capture, FLEET_CHAT}};

fn amount(cents: i128) -> IskAmount { IskAmount::from_cents(cents).unwrap() }
fn send(id: i64) -> Vec<Value> {
    vec![batch(&[]), Value::Int(id), Value::None, Value::unicode("paid mail"), Value::unicode("body"), Value::Int(0), Value::Int(0)]
}
async fn entries(db: &Db, owner: i64) -> Vec<ledger::Row> {
    ledger::list(db, owner, None, Period::Since(0)).await.unwrap()
}
async fn settings(c: &mut Client, id: i64, cost: f64) {
    let value = list(c, "GetSettings", &[Value::Int(id)]).await.unwrap();
    wire(&value);
    assert_eq!(value_field(&value, "cost"), Some(&Value::Float(cost)));
}


fn settings_node(cost: f64) -> Json {
    json!({"type":"keyval","fields":[
        ["defaultAccess",journal::scalar("int",json!(1))],
        ["defaultMemberAccess",journal::scalar("int",json!(1))],
        ["cost",journal::scalar("float",json!(cost))],
        ["access",{"type":"dict","items":[]}]
    ]})
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL and external flock"]
async fn mailing_list_charges_production_capture() {
    const EXACT: &str = "services::mail::tests::charges::mailing_list_charges_production_capture";
    crate::tests::init_config();
    let db = Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let owner = fixture::create(&db).await.unwrap();
    let member = fixture::create(&db).await.unwrap();
    let test_db = db.clone();
    let result = tokio::spawn(async move {
        characters::set(&test_db, owner.character, amount(1000)).await.unwrap();
        characters::set(&test_db, member.character, amount(250)).await.unwrap();
        let (mut a, _a) = tests::client(test_db.clone(), owner.character).await;
        let (mut b, _b) = tests::client(test_db.clone(), member.character).await;
        // Bootstrap identifiers only. Every captured action and expected state is
        // declared independently below, before any of those actions executes.
        let name = format!("capture {}", owner.character);
        let id = list(&mut a, "Create", &[Value::unicode(&name), Value::Int(1), Value::Int(1), Value::Float(1.25)]).await.unwrap().as_int().unwrap();
        list(&mut b, "Join", &[Value::unicode(&name)]).await.unwrap();
        let new_name = format!("capture new {}", owner.character);
        let mut plan = Vec::new();
        journal::plan_call(&mut plan, "create", owner.character, "mailingListsMgr", "Create", json!([new_name,1,1,1.25]), json!({"type":"int","min":1,"max":i64::MAX}));
        journal::plan_call(&mut plan, "settings-created", owner.character, "mailingListsMgr", "GetSettings", json!([id]), settings_node(1.25));
        let send_args = json!([[],id,null,"paid mail","body",0,0]);
        journal::plan_call(&mut plan, "send-paid", member.character, "mailMgr", "SendMail", send_args.clone(), json!({"type":"int","min":1,"max":i64::MAX}));
        plan.push(json!({"id":"paid-state","kind":"state","observed":{"sender_cents":125,"owner_cents":1125,"sender_journals":1,"owner_journals":1,"sender_mail":1,"owner_mail":1}}));
        journal::plan_call(&mut plan, "set-cost", owner.character, "mailingListsMgr", "SetDefaultAccess", json!([id,1,1,2.5]), json!({"type":"none"}));
        journal::plan_call(&mut plan, "settings-updated", owner.character, "mailingListsMgr", "GetSettings", json!([id]), settings_node(2.5));
        journal::plan_call(&mut plan, "send-insufficient", member.character, "mailMgr", "SendMail", send_args.clone(), json!({"type":"error","message":infinity_core::messages::MSG_NOT_ENOUGH_MONEY,"params":{"type":"dict","items":[[journal::scalar("text",json!("balance")),journal::scalar("float",json!(1.25))],[journal::scalar("text",json!("amount")),journal::scalar("float",json!(2.5))]]}}));
        plan.push(json!({"id":"rollback-state","kind":"state","observed":{"sender_cents":125,"owner_cents":1125,"sender_journals":1,"owner_journals":1,"sender_mail":1,"owner_mail":1}}));
        journal::plan_call(&mut plan, "owner-exempt", owner.character, "mailMgr", "SendMail", send_args.clone(), json!({"type":"int","min":1,"max":i64::MAX}));
        journal::plan_call(&mut plan, "grant-operator", owner.character, "mailingListsMgr", "SetMembersOperator", json!([id,[member.character]]), json!({"type":"none"}));
        journal::plan_call(&mut plan, "operator-settings-denied", member.character, "mailingListsMgr", "SetDefaultAccess", json!([id,1,1,0]), json!({"type":"error","message":infinity_core::messages::MSG_CUSTOM_NOTIFY,"params":{"type":"dict","items":[[journal::scalar("text",json!("notify")),journal::scalar("text",json!(infinity_core::messages::mail::PERMISSION_DENIED))]]}}));
        journal::plan_call(&mut plan, "operator-exempt", member.character, "mailMgr", "SendMail", send_args.clone(), json!({"type":"int","min":1,"max":i64::MAX}));
        plan.push(json!({"id":"exempt-state","kind":"state","observed":{"sender_cents":125,"owner_cents":1125,"sender_journals":1,"owner_journals":1,"sender_mail":3,"owner_mail":3}}));
        journal::plan_call(&mut plan, "clear-operator", owner.character, "mailingListsMgr", "SetMembersClear", json!([id,[member.character]]), json!({"type":"none"}));
        journal::plan_call(&mut plan, "clear-cost", owner.character, "mailingListsMgr", "SetDefaultAccess", json!([id,1,1,0]), json!({"type":"none"}));
        journal::plan_call(&mut plan, "settings-cleared", owner.character, "mailingListsMgr", "GetSettings", json!([id]), settings_node(0.0));
        journal::plan_call(&mut plan, "send-free", member.character, "mailMgr", "SendMail", send_args, json!({"type":"int","min":1,"max":i64::MAX}));
        journal::plan_call(&mut plan, "settings-reconnected", owner.character, "mailingListsMgr", "GetSettings", json!([id]), settings_node(0.0));
        plan.push(json!({"id":"free-state","kind":"state","observed":{"sender_cents":125,"owner_cents":1125,"sender_journals":1,"owner_journals":1,"sender_mail":4,"owner_mail":4}}));
        let mut capture = Capture::freeze(FLEET_CHAT, "mail", EXACT, plan);
        let created = capture.call(&mut a, "create", "mailingListsMgr", "Create", &[Value::unicode(&new_name), Value::Int(1), Value::Int(1), Value::Float(1.25)], None).await.unwrap().as_int().unwrap();
        assert_eq!(infinity_storage::dao::mailing_lists::get_info(&test_db, created).await.unwrap().unwrap().cost, "1.25");
        capture.call(&mut a, "settings-created", "mailingListsMgr", "GetSettings", &[Value::Int(id)], None).await.unwrap();
        settings(&mut a, id, 1.25).await;
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        b.world.register_pilot(owner.character, tx);
        let message = capture.call(&mut b, "send-paid", "mailMgr", "SendMail", &send(id), None).await.unwrap().as_int().unwrap();
        capture.state("paid-state", observed(&test_db, owner.character, member.character).await);
        assert_charge_journals(&test_db, owner.character, member.character, id).await;
        assert!(infinity_storage::dao::mail::statuses(&test_db, owner.character).await.unwrap().iter().any(|row| row.message_id == message));
        let events: Vec<_> = std::iter::from_fn(|| rx.try_recv().ok()).collect();
        assert!(events.iter().any(|(event, _)| event == "OnMailSent"));
        capture.call(&mut a, "set-cost", "mailingListsMgr", "SetDefaultAccess", &[Value::Int(id), Value::Int(1), Value::Int(1), Value::Float(2.5)], None).await.unwrap();
        capture.call(&mut a, "settings-updated", "mailingListsMgr", "GetSettings", &[Value::Int(id)], None).await.unwrap();
        settings(&mut a, id, 2.5).await;
        let before_owner = infinity_storage::dao::mail::statuses(&test_db, owner.character).await.unwrap().len();
        let before_member = infinity_storage::dao::mail::statuses(&test_db, member.character).await.unwrap().len();
        assert!(matches!(capture.call(&mut b, "send-insufficient", "mailMgr", "SendMail", &send(id), None).await, Err(CallError::User { msg, .. }) if msg == infinity_core::messages::MSG_NOT_ENOUGH_MONEY));
        capture.state("rollback-state", observed(&test_db, owner.character, member.character).await);
        assert_charge_journals(&test_db, owner.character, member.character, id).await;
        assert_eq!(infinity_storage::dao::mail::statuses(&test_db, owner.character).await.unwrap().len(), before_owner);
        assert_eq!(infinity_storage::dao::mail::statuses(&test_db, member.character).await.unwrap().len(), before_member);
        assert!(rx.try_recv().is_err());
        capture.call(&mut a, "owner-exempt", "mailMgr", "SendMail", &send(id), None).await.unwrap();
        capture.call(&mut a, "grant-operator", "mailingListsMgr", "SetMembersOperator", &[Value::Int(id), batch(&[member.character])], None).await.unwrap();
        assert!(capture.call(&mut b, "operator-settings-denied", "mailingListsMgr", "SetDefaultAccess", &[Value::Int(id), Value::Int(1), Value::Int(1), Value::Int(0)], None).await.is_err());
        capture.call(&mut b, "operator-exempt", "mailMgr", "SendMail", &send(id), None).await.unwrap();
        capture.state("exempt-state", observed(&test_db, owner.character, member.character).await);
        assert_charge_journals(&test_db, owner.character, member.character, id).await;
        capture.call(&mut a, "clear-operator", "mailingListsMgr", "SetMembersClear", &[Value::Int(id), batch(&[member.character])], None).await.unwrap();
        capture.call(&mut a, "clear-cost", "mailingListsMgr", "SetDefaultAccess", &[Value::Int(id), Value::Int(1), Value::Int(1), Value::Int(0)], None).await.unwrap();
        capture.call(&mut a, "settings-cleared", "mailingListsMgr", "GetSettings", &[Value::Int(id)], None).await.unwrap();
        settings(&mut a, id, 0.0).await;
        capture.call(&mut b, "send-free", "mailMgr", "SendMail", &send(id), None).await.unwrap();
        let cold = Db::connect(&crate::tests::database::test_database()).await.unwrap();
        let (mut reconnected, _peer) = tests::client(cold, owner.character).await;
        capture.call(&mut reconnected, "settings-reconnected", "mailingListsMgr", "GetSettings", &[Value::Int(id)], None).await.unwrap();
        settings(&mut reconnected, id, 0.0).await;
        capture.state("free-state", observed(&test_db, owner.character, member.character).await);
        assert_charge_journals(&test_db, owner.character, member.character, id).await;
        capture.finish();
    }).await;
    crate::dao::mailing_lists::tests::cleanup(&db, owner.character, &[owner.character, member.character]).await.unwrap();
    for person in [owner, member] { fixture::cleanup(&db, person).await.unwrap(); }
    result.unwrap();
}

async fn observed(db: &Db, owner: i64, sender: i64) -> Json {
    json!({
        "sender_cents":wallets::balance(db,sender).await.unwrap().cents(),
        "owner_cents":wallets::balance(db,owner).await.unwrap().cents(),
        "sender_journals":entries(db,sender).await.len(),
        "owner_journals":entries(db,owner).await.len(),
        "sender_mail":infinity_storage::dao::mail::statuses(db,sender).await.unwrap().len(),
        "owner_mail":infinity_storage::dao::mail::statuses(db,owner).await.unwrap().len()
    })
}

async fn assert_charge_journals(db: &Db, owner: i64, member: i64, list: i64) {
    assert_eq!(wallets::balance(db, member).await.unwrap(), amount(125));
    assert_eq!(wallets::balance(db, owner).await.unwrap(), amount(1125));
    for (person, signed, balance) in [(member, -125, "1.25"), (owner, 125, "11.25")] {
        let rows = entries(db, person).await;
        assert_eq!(rows.len(), 1);
        let row = &rows[0];
        assert_eq!(row.entry_type_id, REF_PLAYER_DONATION);
        assert_eq!((row.owner1, row.owner2, row.reference_id), (member, owner, list));
        assert_eq!(row.amount, amount(signed));
        assert_eq!(row.balance, balance);
    }
}
