//! Dividend conservation, replay and master-wallet authorization.
use super::fixtures;
use infinity_core::consts::ACCOUNT_CASH;
use infinity_storage::dao::corporations::shares as ledger;
use crate::db::outbox::Outbox;
use infinity_social::corps::dividends::payout_core;
use crate::progress::{prepare_batch, AfterCommit, Registry};

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL and external flock"]
async fn mixed_holders_receive_floored_amounts_from_master_only() {
    let (client, connection) = crate::tests::database::test_database().to_pg_config().unwrap().connect(tokio_postgres::NoTls).await.unwrap();
    let mut wrapper = deadpool_postgres::ClientWrapper::new(client, tokio::spawn(async move { connection.await.unwrap(); }));
    let tx = crate::db::Transaction::from(wrapper.transaction().await.unwrap());
    let ceo = fixtures::character(&tx).await;
    let person = fixtures::character(&tx).await;
    let other_ceo = fixtures::character(&tx).await;
    let issuer = fixtures::corporation(&tx, ceo).await;
    let other = fixtures::corporation(&tx, other_ceo).await;
    assert!(ledger::initialize(&tx, issuer, 1000).await.unwrap());
    assert!(ledger::transfer(&tx, issuer, issuer, person, 1).await.unwrap());
    assert!(ledger::transfer(&tx, issuer, issuer, other, 2).await.unwrap());
    tx.execute("UPDATE game.characters SET balance=0 WHERE character_id=$1", &[&person]).await.unwrap();
    tx.execute("INSERT INTO game.corp_wallets (corporation_id,account_key,balance) VALUES ($1,$3,10),($1,$4,100),($2,$3,0)", &[&issuer, &other, &ACCOUNT_CASH, &(ACCOUNT_CASH + 1)]).await.unwrap();
    let op = ledger::operation_id(&tx).await.unwrap();
    let mut effects = Outbox::<()>::default();
    payout_core(&tx, &mut effects, op, ceo, issuer, true, 1.0, 1).await.unwrap();
    let row = tx.query_one("SELECT (SELECT balance::text FROM game.corp_wallets WHERE corporation_id=$1 AND account_key=$4) AS master, (SELECT balance::text FROM game.corp_wallets WHERE corporation_id=$1 AND account_key=$5) AS division, (SELECT balance::text FROM game.corp_wallets WHERE corporation_id=$2 AND account_key=$4) AS corporate, (SELECT balance::text FROM game.characters WHERE character_id=$3) AS personal, (SELECT distributed::float8 FROM game.corp_dividends WHERE operation_id=$6) AS distributed", &[&issuer, &other, &person, &ACCOUNT_CASH, &(ACCOUNT_CASH + 1), &op]).await.unwrap();
    assert_eq!(infinity_core::isk::IskAmount::parse_decimal(&row.get::<_, String>("master")).unwrap(), infinity_core::isk::IskAmount::from_cents(901).unwrap());
    assert_eq!(infinity_core::isk::IskAmount::parse_decimal(&row.get::<_, String>("division")).unwrap(), infinity_core::isk::IskAmount::from_cents(10_000).unwrap());
    assert_eq!(infinity_core::isk::IskAmount::parse_decimal(&row.get::<_, String>("corporate")).unwrap(), infinity_core::isk::IskAmount::from_cents(66).unwrap());
    assert_eq!(infinity_core::isk::IskAmount::parse_decimal(&row.get::<_, String>("personal")).unwrap(), infinity_core::isk::IskAmount::from_cents(33).unwrap());
    assert_eq!(row.get::<_, f64>("distributed"), 0.99);
    let receipt = tx.query_one("SELECT count(*) AS count, sum(shares)::bigint AS shares, sum(amount)::text AS total FROM game.corp_dividend_recipients WHERE operation_id=$1", &[&op]).await.unwrap();
    assert_eq!(receipt.get::<_, i64>("count"), 2);
    assert_eq!(receipt.get::<_, i64>("shares"), 3);
    assert_eq!(receipt.get::<_, String>("total"), "0.99");
    let invocation = (u128::from(crate::handshake::random_u64()) << u64::BITS) | u128::from(crate::handshake::random_u64());
    let inserted = prepare_batch(&mut effects, &tx, invocation, &Registry::default()).await.unwrap();
    assert!(!inserted.is_empty());
    let _publication = effects.after_commit(&Registry::default(), &inserted);
    assert!(!effects.into_entries().is_empty());
    tx.execute("UPDATE game.corporations SET ceo_id=$2 WHERE corporation_id=$1", &[&issuer, &person]).await.unwrap();
    tx.execute("UPDATE game.characters SET corporation_id=1 WHERE character_id=$1", &[&ceo]).await.unwrap();
    let mut replay = Outbox::<()>::default();
    payout_core(&tx, &mut replay, op, ceo, -1, true, f64::NAN, 1).await.unwrap();
    assert!(replay.into_entries().is_empty());
    assert_eq!(tx.query_one("SELECT count(*) AS count FROM game.corp_dividends WHERE operation_id=$1", &[&op]).await.unwrap().get::<_, i64>("count"), 1);
    let after = tx.query_one("SELECT (SELECT balance::text FROM game.corp_wallets WHERE corporation_id=$1 AND account_key=$4) AS master, (SELECT balance::text FROM game.corp_wallets WHERE corporation_id=$2 AND account_key=$4) AS corporate, (SELECT balance::text FROM game.characters WHERE character_id=$3) AS personal", &[&issuer, &other, &person, &ACCOUNT_CASH]).await.unwrap();
    assert_eq!(infinity_core::isk::IskAmount::parse_decimal(&after.get::<_, String>("master")).unwrap(), infinity_core::isk::IskAmount::from_cents(901).unwrap());
    assert_eq!(infinity_core::isk::IskAmount::parse_decimal(&after.get::<_, String>("corporate")).unwrap(), infinity_core::isk::IskAmount::from_cents(66).unwrap());
    assert_eq!(infinity_core::isk::IskAmount::parse_decimal(&after.get::<_, String>("personal")).unwrap(), infinity_core::isk::IskAmount::from_cents(33).unwrap());
    tx.execute("UPDATE game.characters SET corporation_id=$1 WHERE character_id=$2", &[&issuer, &ceo]).await.unwrap();
    tx.execute("UPDATE game.corporations SET ceo_id=$2 WHERE corporation_id=$1", &[&issuer, &ceo]).await.unwrap();
    for amount in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, 0.0, -1.0] {
        let mut effects = Outbox::<()>::default();
        assert!(payout_core(&tx, &mut effects, ledger::operation_id(&tx).await.unwrap(), ceo, issuer, true, amount, 1).await.is_err());
        assert!(effects.into_entries().is_empty());
    }
    let mut effects = Outbox::<()>::default();
    assert!(payout_core(&tx, &mut effects, ledger::operation_id(&tx).await.unwrap(), person, issuer, true, 1.0, 1).await.is_err());
    assert!(effects.into_entries().is_empty());
    tx.rollback().await.unwrap();
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL and external flock"]
async fn missing_recipients_insufficient_master_and_unsafe_amount_roll_back() {
    let mut client = fixtures::connect().await;
    let mut tx = client.transaction().await.unwrap();
    let ceo = fixtures::character(&tx).await;
    let holder = fixtures::character(&tx).await;
    let issuer = fixtures::corporation(&tx, ceo).await;
    assert!(ledger::initialize(&tx, issuer, 1000).await.unwrap());
    tx.execute("INSERT INTO game.corp_wallets (corporation_id,account_key,balance) VALUES ($1,$2,0),($1,$3,1000000)", &[&issuer, &ACCOUNT_CASH, &(ACCOUNT_CASH + 1)]).await.unwrap();
    let op = ledger::operation_id(&tx).await.unwrap();
    let savepoint = tx.transaction().await.unwrap();
    let mut effects = Outbox::<()>::default();
    assert!(payout_core(&savepoint, &mut effects, op, ceo, issuer, true, 10.0, 1).await.is_err());
    assert!(effects.into_entries().is_empty());
    savepoint.rollback().await.unwrap();
    assert!(ledger::transfer(&tx, issuer, issuer, holder, 1).await.unwrap());
    for amount in [10.0, 1e35] {
        let op = ledger::operation_id(&tx).await.unwrap();
        let savepoint = tx.transaction().await.unwrap();
        let mut effects = Outbox::<()>::default();
        assert!(payout_core(&savepoint, &mut effects, op, ceo, issuer, true, amount, 1).await.is_err());
        assert!(effects.into_entries().is_empty());
        savepoint.rollback().await.unwrap();
        let count: i64 = tx.query_one("SELECT count(*) AS count FROM game.corp_dividends WHERE operation_id=$1", &[&op]).await.unwrap().get("count");
        assert_eq!(count, 0);
    }
    let division: String = tx.query_one("SELECT balance::text AS balance FROM game.corp_wallets WHERE corporation_id=$1 AND account_key=$2", &[&issuer, &(ACCOUNT_CASH + 1)]).await.unwrap().get("balance");
    assert_eq!(infinity_core::isk::IskAmount::parse_decimal(&division).unwrap(), infinity_core::isk::IskAmount::from_cents(100_000_000).unwrap());
    tx.rollback().await.unwrap();
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL and external flock"]
async fn numeric_allocations_with_inexact_float_roundtrip_are_refused() {
    use infinity_storage::dao::corporations::dividends;
    let mut client = fixtures::connect().await;
    let tx = client.transaction().await.unwrap();
    let ceo = fixtures::character(&tx).await;
    let first = fixtures::character(&tx).await;
    let second = fixtures::character(&tx).await;
    let issuer = fixtures::corporation(&tx, ceo).await;
    assert!(ledger::initialize(&tx, issuer, 1000).await.unwrap());
    assert!(ledger::transfer(&tx, issuer, issuer, first, 1).await.unwrap());
    assert!(ledger::transfer(&tx, issuer, issuer, second, 2).await.unwrap());
    let op = ledger::operation_id(&tx).await.unwrap();
    let amount = 100_000_000_000_000.0;
    assert!(dividends::claim(&tx, op, issuer, ACCOUNT_CASH, amount, ceo, 1, true).await.unwrap());
    assert!(dividends::allocate(&tx, op, issuer, amount).await.unwrap().is_none());
    let count: i64 = tx.query_one("SELECT count(*) AS count FROM game.corp_dividend_recipients WHERE operation_id=$1", &[&op]).await.unwrap().get("count");
    assert_eq!(count, 0);
    tx.rollback().await.unwrap();
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL and external flock"]
async fn zero_cent_recipient_is_recorded_without_spending_residue() {
    let mut client = fixtures::connect().await;
    let tx = client.transaction().await.unwrap();
    let ceo = fixtures::character(&tx).await;
    let small = fixtures::character(&tx).await;
    let large = fixtures::character(&tx).await;
    let issuer = fixtures::corporation(&tx, ceo).await;
    assert!(ledger::initialize(&tx, issuer, 1000).await.unwrap());
    assert!(ledger::transfer(&tx, issuer, issuer, small, 1).await.unwrap());
    assert!(ledger::transfer(&tx, issuer, issuer, large, 999).await.unwrap());
    tx.execute("INSERT INTO game.corp_wallets (corporation_id,account_key,balance) VALUES ($1,$2,2)", &[&issuer, &ACCOUNT_CASH]).await.unwrap();
    let op = ledger::operation_id(&tx).await.unwrap();
    let mut effects = Outbox::<()>::default();
    payout_core(&tx, &mut effects, op, ceo, issuer, true, 1.0, 1).await.unwrap();
    let rows = tx.query("SELECT holder_id,amount::text AS amount FROM game.corp_dividend_recipients WHERE operation_id=$1 ORDER BY holder_id", &[&op]).await.unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows.iter().find(|r| r.get::<_, i64>("holder_id") == small).unwrap().get::<_, String>("amount"), "0.00");
    assert_eq!(rows.iter().find(|r| r.get::<_, i64>("holder_id") == large).unwrap().get::<_, String>("amount"), "0.99");
    let master: String = tx.query_one("SELECT balance::text AS balance FROM game.corp_wallets WHERE corporation_id=$1 AND account_key=$2", &[&issuer, &ACCOUNT_CASH]).await.unwrap().get("balance");
    assert_eq!(infinity_core::isk::IskAmount::parse_decimal(&master).unwrap(), infinity_core::isk::IskAmount::from_cents(101).unwrap());
    tx.rollback().await.unwrap();
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL and external flock"]
async fn fractional_request_is_floored_per_holder_without_prerounding() {
    let mut client = fixtures::connect().await;
    let tx = client.transaction().await.unwrap();
    let ceo = fixtures::character(&tx).await;
    let first = fixtures::character(&tx).await;
    let second = fixtures::character(&tx).await;
    let issuer = fixtures::corporation(&tx, ceo).await;
    assert!(ledger::initialize(&tx, issuer, 2).await.unwrap());
    assert!(ledger::transfer(&tx, issuer, issuer, first, 1).await.unwrap());
    assert!(ledger::transfer(&tx, issuer, issuer, second, 1).await.unwrap());
    tx.execute("INSERT INTO game.corp_wallets (corporation_id,account_key,balance) VALUES ($1,$2,2)", &[&issuer, &ACCOUNT_CASH]).await.unwrap();
    let op = ledger::operation_id(&tx).await.unwrap();
    let mut effects = Outbox::<()>::default();
    payout_core(&tx, &mut effects, op, ceo, issuer, true, 0.015, 1).await.unwrap();
    assert!(effects.into_entries().is_empty());
    let row = tx.query_one("SELECT requested::float8 AS requested, distributed::float8 AS distributed, (SELECT balance::text FROM game.corp_wallets WHERE corporation_id=$2 AND account_key=$3) AS master, (SELECT count(*) FROM game.corp_dividend_recipients WHERE operation_id=$1 AND amount=0) AS zero_count FROM game.corp_dividends WHERE operation_id=$1", &[&op, &issuer, &ACCOUNT_CASH]).await.unwrap();
    assert_eq!(row.get::<_, f64>("requested"), 0.015);
    assert_eq!(row.get::<_, f64>("distributed"), 0.0);
    assert_eq!(infinity_core::isk::IskAmount::parse_decimal(&row.get::<_, String>("master")).unwrap(), infinity_core::isk::IskAmount::from_cents(200).unwrap());
    assert_eq!(row.get::<_, i64>("zero_count"), 2);
    assert!(ledger::transfer(&tx, issuer, second, first, 1).await.unwrap());
    let op = ledger::operation_id(&tx).await.unwrap();
    let mut effects = Outbox::<()>::default();
    payout_core(&tx, &mut effects, op, ceo, issuer, true, 0.015, 1).await.unwrap();
    let row = tx.query_one("SELECT requested::float8 AS requested, distributed::float8 AS distributed, (SELECT balance::text FROM game.corp_wallets WHERE corporation_id=$2 AND account_key=$3) AS master FROM game.corp_dividends WHERE operation_id=$1", &[&op, &issuer, &ACCOUNT_CASH]).await.unwrap();
    assert_eq!(row.get::<_, f64>("requested"), 0.015);
    assert_eq!(row.get::<_, f64>("distributed"), 0.01);
    assert_eq!(infinity_core::isk::IskAmount::parse_decimal(&row.get::<_, String>("master")).unwrap(), infinity_core::isk::IskAmount::from_cents(199).unwrap());
    tx.rollback().await.unwrap();
}

fn dividend_journal(corp: i64, recipient: i64, amount: f64, balance: f64, description: &str, first: i64, date: i64) -> serde_json::Value {
    use crate::services::tests::journal::scalar;
    use serde_json::json;
    json!({"type":"list","items":[{"type":"keyval","fields":[
        ["transactionID",{"type":"int","min":first,"max":first+16}],
        ["transactionDate",{"type":"int","min":date,"max":date+infinity_core::consts::FILETIME_DAY}],
        ["entryTypeID",scalar("int",json!(38))],["ownerID1",scalar("int",json!(corp))],
        ["ownerID2",scalar("int",json!(recipient))],["referenceID",scalar("int",json!(corp))],
        ["amount",scalar("float",json!(amount))],["balance",scalar("float",json!(balance))],
        ["description",scalar("text",json!(description))]
    ]}]})
}

fn assert_dividend_journal(rows: &marshal::Value, corp: i64, recipient: i64, amount: f64, balance: f64) {
    use infinity_service::values::value_field;
    use marshal::Value;
    let rows = rows.items().unwrap();
    assert_eq!(rows.len(),1);
    for (key,value) in [("entryTypeID",Value::Int(38)),("ownerID1",Value::Int(corp)),("ownerID2",Value::Int(recipient)),("referenceID",Value::Int(corp)),("amount",Value::Float(amount)),("balance",Value::Float(balance))] {
        assert_eq!(value_field(&rows[0],key),Some(&value));
    }
}

fn dividend_notice(corp: i64, members: bool, amount: &str, first: i64, date: i64) -> serde_json::Value {
    use crate::services::tests::journal::scalar;
    use serde_json::json;
    json!({"type":"tuple","items":[
        {"type":"int","min":first,"max":first+12},scalar("int",json!(23)),
        scalar("int",json!(corp)),{"type":"int","min":date,"max":date+infinity_core::consts::FILETIME_DAY},
        scalar("str",json!(format!("isMembers: {members}\ncorpID: {corp}\namount: {amount}\n")))
    ]})
}

async fn dividend_assets(db: &crate::db::Db, corp: i64, people: &[i64]) -> serde_json::Value {
    use infinity_core::isk::IskAmount;
    use serde_json::json;
    let mut balances = Vec::new();
    for person in people {
        balances.push(infinity_economy::wallets::balance(db,*person).await.unwrap().cents());
    }
    let main = infinity_economy::wallets::corp_balance(db,corp,ACCOUNT_CASH).await.unwrap();
    let secondary = infinity_economy::wallets::corp_balance(db,corp,ACCOUNT_CASH+1).await.unwrap();
    let row = db.query_one("SELECT (SELECT count(*) FROM game.corp_dividends WHERE corporation_id=$1) AS receipts, (SELECT count(*) FROM game.corp_dividend_recipients r JOIN game.corp_dividends d USING(operation_id) WHERE d.corporation_id=$1) AS recipients, (SELECT count(*) FROM game.wallet_journal j JOIN game.wallet_accounts a USING(account_id) WHERE a.owner_id=$1 OR a.owner_id=ANY($2)) AS journal, (SELECT count(*) FROM game.notifications WHERE sender_id=$1 AND receiver_id=ANY($2)) AS notices", &[&corp,&people]).await.unwrap();
    assert_eq!(main.checked_add(balances.iter().fold(IskAmount::ZERO, |sum, cents| sum.checked_add(IskAmount::from_cents(*cents).unwrap()).unwrap())).unwrap().cents(), 1000);
    json!({"corporation_cents":main.cents(),"secondary_cents":secondary.cents(),"personal_cents":balances,
        "receipts":row.get::<_,i64>("receipts"),"recipients":row.get::<_,i64>("recipients"),
        "journal":row.get::<_,i64>("journal"),"notifications":row.get::<_,i64>("notices")})
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL and external flock"]
async fn members_and_shareholders_dispatch_ledger_and_notifications() {
    use crate::services::tests::{self,fixture,journal::{self as capture,Capture,CONTACTS_ACCESS}};
    use infinity_core::{consts::ROLE_DIRECTOR,messages::{self,corporations as text}};
    use infinity_service::values::value_field;
    use marshal::Value;
    use serde_json::json;
    const EXACT: &str = "services::corps::tests::dividends::members_and_shareholders_dispatch_ledger_and_notifications";
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let ceo = fixture::create(&db).await.unwrap();
    let member = fixture::create(&db).await.unwrap();
    let outsider = fixture::create(&db).await.unwrap();
    let corp = fixture::create_corporation(&db,ceo.character,60000001).await.unwrap();
    fixture::assign_corporation(&db,ceo.character,corp,ROLE_DIRECTOR).await.unwrap();
    fixture::assign_corporation(&db,member.character,corp,0).await.unwrap();
    let people = [ceo.character,member.character,outsider.character];
    db.execute("UPDATE game.characters SET balance=0 WHERE character_id=ANY($1)", &[&&people[..]]).await.unwrap();
    db.execute("INSERT INTO game.corp_wallets(corporation_id,account_key,balance) VALUES($1,$2,10),($1,$3,500)", &[&corp,&ACCOUNT_CASH,&(ACCOUNT_CASH+1)]).await.unwrap();
    assert!(ledger::initialize(&db,corp,1000).await.unwrap());
    assert!(ledger::transfer(&db,corp,corp,outsider.character,1).await.unwrap());
    let work = db.clone();
    let outcome = tokio::spawn(async move {
        let (mut client,_peer) = tests::client(work.clone(),ceo.character).await;
        client.session.apply(vec![("corpid",Value::Int(corp)),("corpAccountKey",Value::Int(i64::from(ACCOUNT_CASH+1)))]);
        fixture::organization_content(&work,&client.sde,&client.world).await;
        let (sender,mut member_rx) = tokio::sync::mpsc::unbounded_channel();
        let (sender2,mut outsider_rx) = tokio::sync::mpsc::unbounded_channel();
        client.world.register_pilot(member.character,sender);
        client.world.register_pilot(outsider.character,sender2);
        let first: i64 = work.query_one("SELECT last_value AS id FROM game.wallet_journal_journal_id_seq",&[]).await.unwrap().get("id");
        let notice_first: i64 = work.query_one("SELECT last_value AS id FROM game.notifications_notification_id_seq",&[]).await.unwrap().get("id");
        let date = infinity_core::time::filetime_now();
        let mut plan = Vec::new();
        capture::plan_call(&mut plan,"members",ceo.character,"corpRegistry","PayoutDividend",json!([false,1.019]),json!({"type":"none"}));
        plan.push(json!({"id":"member_notifications","kind":"notification","stream":member.character.to_string(),"service":"OnNotificationReceived","expected":dividend_notice(corp,true,"0.50",notice_first,date)}));
        capture::plan_call(&mut plan,"member_journal",member.character,"account","GetTransactions",json!([1000,null,null,false]),dividend_journal(corp,member.character,0.5,0.5,text::MEMBER_DIVIDEND,first,date));
        capture::plan_call(&mut plan,"corp_journal",ceo.character,"account","GetTransactions",json!([1000,null,null,true]),dividend_journal(corp,2,-1.0,9.0,text::MEMBER_DIVIDENDS,first,date));
        capture::plan_call(&mut plan,"member_stored",member.character,"notificationMgr","GetByGroupID",json!([3]),json!({"type":"list","items":[{"type":"keyval","fields":[
            ["notificationID",{"type":"int","min":notice_first,"max":notice_first+12}],
            ["typeID",capture::scalar("int",json!(23))],["senderID",capture::scalar("int",json!(corp))],
            ["receiverID",capture::scalar("int",json!(member.character))],["processed",capture::scalar("bool",json!(false))],
            ["created",{"type":"int","min":date,"max":date+infinity_core::consts::FILETIME_DAY}],
            ["data",capture::scalar("str",json!(format!("isMembers: true\ncorpID: {corp}\namount: 0.50\n")))]
        ]}]}));
        capture::plan_call(&mut plan,"shareholders",ceo.character,"corpRegistry","PayoutDividend",json!([true,0.015]),json!({"type":"none"}));
        plan.push(json!({"id":"shareholder_notifications","kind":"notification","stream":outsider.character.to_string(),"service":"OnNotificationReceived","expected":dividend_notice(corp,false,"0.01",notice_first,date)}));
        capture::plan_call(&mut plan,"shareholder_journal",outsider.character,"account","GetTransactions",json!([1000,null,null,false]),dividend_journal(corp,outsider.character,0.01,0.01,"Shareholder dividend",first,date));
        let refusal = |message| json!({"type":"error","message":messages::MSG_CUSTOM_NOTIFY,"params":{"type":"dict","items":[[capture::scalar("text",json!("notify")),capture::scalar("unicode",json!(message))]]}});
        capture::plan_call(&mut plan,"non_ceo",member.character,"corpRegistry","PayoutDividend",json!([false,1.0]),refusal(text::DIVIDEND_AUTHORITY_REQUIRED));
        capture::plan_call(&mut plan,"subcent",ceo.character,"corpRegistry","PayoutDividend",json!([false,0.019]),refusal(text::INVALID_DIVIDEND));
        capture::plan_call(&mut plan,"insufficient",ceo.character,"corpRegistry","PayoutDividend",json!([false,100.0]),json!({"type":"error","message":messages::MSG_NOT_ENOUGH_MONEY,"params":{"type":"dict","items":[[capture::scalar("text",json!("balance")),capture::scalar("float",json!(8.99))],[capture::scalar("text",json!("amount")),capture::scalar("float",json!(100.0))]]}}));
        let expected_assets = json!({"corporation_cents":899,"secondary_cents":50000,"personal_cents":[50,50,1],"receipts":2,"recipients":3,"journal":5,"notifications":3});
        plan.push(json!({"id":"assets","kind":"state","stream":ceo.character.to_string(),"observed":expected_assets}));
        let mut cap = Capture::freeze(CONTACTS_ACCESS,"dividends",EXACT,plan);
        assert_eq!(cap.call(&mut client,"members","corpRegistry","PayoutDividend",&[Value::Bool(false),Value::Float(1.019)],None).await.unwrap(),Value::None);
        let notices: Vec<_> = std::iter::from_fn(|| member_rx.try_recv().ok()).collect();
        let args = &notices.iter().find(|(event,_)| event=="OnNotificationReceived").unwrap().1;
        cap.notification("member_notifications",member.character,"OnNotificationReceived",args);
        assert_eq!(notices.iter().filter(|(event,_)| event=="OnNotificationReceived").count(),1);
        client.session.apply(vec![("charid",Value::Int(member.character))]);
        let args = [Value::Int(ACCOUNT_CASH.into()),Value::None,Value::None,Value::Bool(false)];
        let rows = cap.call(&mut client,"member_journal","account","GetTransactions",&args,None).await.unwrap();
        assert_dividend_journal(&rows,corp,member.character,0.5,0.5);
        client.session.apply(vec![("charid",Value::Int(ceo.character)),("corpAccountKey",Value::Int(ACCOUNT_CASH.into()))]);
        let args = [Value::Int(ACCOUNT_CASH.into()),Value::None,Value::None,Value::Bool(true)];
        let corporate = cap.call(&mut client,"corp_journal","account","GetTransactions",&args,None).await.unwrap();
        assert_dividend_journal(&corporate,corp,2,-1.0,9.0);
        client.session.apply(vec![("charid",Value::Int(member.character))]);
        let stored = cap.call(&mut client,"member_stored","notificationMgr","GetByGroupID",&[Value::Int(3)],None).await.unwrap();
        assert_eq!(stored.items().unwrap().len(),1);
        assert_eq!(value_field(&stored.items().unwrap()[0],"data").unwrap().as_text().unwrap(),format!("isMembers: true\ncorpID: {corp}\namount: 0.50\n"));
        client.session.apply(vec![("charid",Value::Int(ceo.character))]);
        cap.call(&mut client,"shareholders","corpRegistry","PayoutDividend",&[Value::Bool(true),Value::Float(0.015)],None).await.unwrap();
        let notices: Vec<_> = std::iter::from_fn(|| outsider_rx.try_recv().ok()).collect();
        let args = &notices.iter().find(|(event,_)| event=="OnNotificationReceived").unwrap().1;
        cap.notification("shareholder_notifications",outsider.character,"OnNotificationReceived",args);
        assert_eq!(notices.iter().filter(|(event,_)| event=="OnNotificationReceived").count(),1);
        client.session.apply(vec![("charid",Value::Int(outsider.character))]);
        let args = [Value::Int(ACCOUNT_CASH.into()),Value::None,Value::None,Value::Bool(false)];
        let shareholder = cap.call(&mut client,"shareholder_journal","account","GetTransactions",&args,None).await.unwrap();
        assert_dividend_journal(&shareholder,corp,outsider.character,0.01,0.01);
        let before = dividend_assets(&work,corp,&people).await;
        assert_eq!(before,expected_assets);
        for (id,who,amount) in [("non_ceo",member.character,1.0),("subcent",ceo.character,0.019),("insufficient",ceo.character,100.0)] {
            client.session.apply(vec![("charid",Value::Int(who))]);
            assert!(matches!(cap.call(&mut client,id,"corpRegistry","PayoutDividend",&[Value::Bool(false),Value::Float(amount)],None).await,Err(infinity_service::call::CallError::User { .. })));
            assert_eq!(dividend_assets(&work,corp,&people).await,before);
            assert!(member_rx.try_recv().is_err() && outsider_rx.try_recv().is_err());
        }
        // A replay of the committed operation is inert even after the caller changes.
        let op: i64 = work.query_one("SELECT operation_id FROM game.corp_dividends WHERE corporation_id=$1 AND NOT pay_shareholders",&[&corp]).await.unwrap().get("operation_id");
        work.transaction(|tx,out: &mut Outbox<()>| Box::pin(async move { payout_core(tx,out,op,outsider.character,corp,false,1.019,date).await }), |(),out| async move { assert!(out.into_entries().is_empty()); Ok::<_,infinity_service::call::CallError>(()) }).await.unwrap();
        cap.state("assets",dividend_assets(&work,corp,&people).await);
        cap.finish();
        client.world.unregister_pilot_generation(member.character,None);
        client.world.unregister_pilot_generation(outsider.character,None);
    }).await;
    db.execute("DELETE FROM game.corp_dividend_recipients WHERE operation_id IN(SELECT operation_id FROM game.corp_dividends WHERE corporation_id=$1)",&[&corp]).await.unwrap();
    db.execute("DELETE FROM game.corp_dividends WHERE corporation_id=$1",&[&corp]).await.unwrap();
    db.execute("DELETE FROM game.corp_share_transfers WHERE corporation_id=$1",&[&corp]).await.unwrap();
    fixture::cleanup_corporation(&db,corp,&[ceo.character,member.character],0).await.unwrap();
    for person in [ceo,member,outsider] { fixture::cleanup(&db,person).await.unwrap(); }
    outcome.unwrap();
}
