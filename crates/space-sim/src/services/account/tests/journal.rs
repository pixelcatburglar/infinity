use infinity_core::time::{filetime_now};
use super::*;
use infinity_core::consts::CLIENT_MAX_ISK;
use infinity_storage::dao::wallets::journal::{self, Period};
use crate::services::tests::journal as capture;
use serde_json::json;


#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE and external flock"]
async fn entry_types_and_personal_journal_dispatch() {
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let fixture = crate::services::tests::fixture::create(&db).await.unwrap();
    let other = crate::services::tests::fixture::create(&db).await.unwrap();
    let test_db = db.clone();
    let result = tokio::spawn(async move {
    let db = test_db;
    let account = infinity_storage::dao::wallets::accounts::ensure(&db, fixture.character, ACCOUNT_CASH).await.unwrap();
    let other_account = infinity_storage::dao::wallets::accounts::ensure(&db, other.character, ACCOUNT_CASH).await.unwrap();
    let now = filetime_now();
    for (id, owner) in [(account.id, fixture.character), (other_account.id, other.character)] {
        journal::append(&db, id, IskAmount::from_cents(100).unwrap(), &journal::Entry { actor_id: owner, entry_type_id: infinity_core::consts::REF_MARKET_TRANSACTION, owner_id1: owner, owner_id2: 42, reference_id: 55, created_at: now, description: "actual", market_transaction_id: None, order_id: None, side: 1 }).await.unwrap();
    }
    let (mut c, _peer) = crate::services::tests::client(db.clone(), fixture.character).await;
    let kwargs = Value::Dict(vec![]);
    let call = Call { request: None, service: "account", method: "GetEntryTypes", args: &[], kwargs: &kwargs, bound: false, bind_params: None };
    let types = crate::services::dispatch(&mut c, &call).await.unwrap();
    let entries = types.items().unwrap();
    for e in c.sde.accounting.iter() {
        assert!(entries.iter().any(|v| infinity_service::values::value_field(v, "entryTypeID") == Some(&Value::Int(e.id.into())) && infinity_service::values::value_field(v, "entryTypeNameID") == Some(&Value::Int(e.name_id.into()))));
    }
    let args = [Value::Int(ACCOUNT_CASH.into()), Value::None, Value::None, Value::Bool(false)];
    let call = Call { request: None, service: "account", method: "GetTransactions", args: &args, kwargs: &kwargs, bound: false, bind_params: None };
    let result = crate::services::dispatch(&mut c, &call).await.unwrap();
    let decoded = marshal::loads(&marshal::dumps(&result)).unwrap();
    let rows = decoded.items().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(infinity_service::values::value_field(&rows[0], "ownerID1"), Some(&Value::Int(fixture.character)));
    let entry_id = infinity_service::values::value_field(&rows[0], "entryTypeID").unwrap();
    assert!(entries.iter().any(|v| infinity_service::values::value_field(v, "entryTypeID") == Some(entry_id)));
    let bad = [Value::Int((ACCOUNT_CASH + DIVISIONS).into()), Value::None, Value::None, Value::Bool(false)];
    let call = Call { args: &bad, ..call };
    assert!(crate::services::dispatch(&mut c, &call).await.is_err());
    }).await;
    let owners = vec![fixture.character, other.character];
    db.execute("DELETE FROM game.wallet_journal WHERE account_id IN (SELECT account_id FROM game.wallet_accounts WHERE owner_id = ANY($1))", &[&owners]).await.unwrap();
    db.execute("DELETE FROM game.wallet_accounts WHERE owner_id = ANY($1)", &[&owners]).await.unwrap();
    crate::services::tests::fixture::cleanup(&db, fixture).await.unwrap();
    crate::services::tests::fixture::cleanup(&db, other).await.unwrap();
    result.unwrap();
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE and external flock"]
async fn journal_dispatch_uses_personal_and_corporate_caps() {
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let ceo = crate::services::tests::fixture::create(&db).await.unwrap();
    let corp = crate::services::tests::fixture::create_corporation(&db, ceo.character, 0).await.unwrap();
    let test_db = db.clone();
    let result = tokio::spawn(async move {
        let db = test_db;
        crate::services::tests::fixture::assign_corporation(&db, ceo.character, corp, infinity_core::consts::ROLE_DIRECTOR).await.unwrap();
        db.execute("INSERT INTO game.corp_wallets (corporation_id,account_key,balance) VALUES ($1,$2,5000000000000000000) ON CONFLICT (corporation_id,account_key) DO UPDATE SET balance=EXCLUDED.balance", &[&corp, &ACCOUNT_CASH]).await.unwrap();
        db.execute("UPDATE game.characters SET balance=5000000000000000000 WHERE character_id=$1", &[&ceo.character]).await.unwrap();
        for owner in [ceo.character, corp] {
            let account = infinity_storage::dao::wallets::accounts::ensure(&db, owner, ACCOUNT_CASH).await.unwrap();
            journal::append(&db, account.id, IskAmount::parse_decimal("5000000000000000000").unwrap(), &journal::Entry { actor_id: ceo.character, entry_type_id: infinity_core::consts::REF_MARKET_TRANSACTION, owner_id1: owner, owner_id2: 42, reference_id: 55, created_at: filetime_now(), description: "", market_transaction_id: None, order_id: None, side: 1 }).await.unwrap();
        }
        let (mut c, _peer) = crate::services::tests::client(db.clone(), ceo.character).await;
        c.session.apply(vec![("corpid", Value::Int(corp))]);
        let kwargs = Value::Dict(vec![]);
        for (is_corp, expected) in [(false, CLIENT_MAX_ISK), (true, 5e18)] {
            let args = [Value::Int(ACCOUNT_CASH.into()), Value::None, Value::None, Value::Bool(is_corp)];
            let call = Call { request: None, service: "account", method: "GetTransactions", args: &args, kwargs: &kwargs, bound: false, bind_params: None };
            let value = super::super::dispatch(&mut c, &call).await.unwrap().unwrap();
            let decoded = marshal::loads(&marshal::dumps(&value)).unwrap();
            let rows = decoded.items().unwrap();
            assert_eq!(rows.len(), 1);
            for field in ["amount", "balance"] {
                assert_eq!(infinity_service::values::value_field(&rows[0], field), Some(&Value::Float(expected)));
            }
        }
    }).await;
    let owners = vec![ceo.character, corp];
    db.execute("DELETE FROM game.wallet_journal WHERE account_id IN (SELECT account_id FROM game.wallet_accounts WHERE owner_id=ANY($1))", &[&owners]).await.unwrap();
    db.execute("DELETE FROM game.wallet_accounts WHERE owner_id=ANY($1)", &[&owners]).await.unwrap();
    db.execute("DELETE FROM game.corp_wallets WHERE corporation_id=$1", &[&corp]).await.unwrap();
    crate::services::tests::fixture::cleanup_corporation(&db, corp, &[ceo.character], 0).await.unwrap();
    crate::services::tests::fixture::cleanup(&db, ceo).await.unwrap();
    result.unwrap();
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE and external flock"]
async fn transfer_success_and_refusals_preserve_bilateral_journal() {
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let a = crate::services::tests::fixture::create(&db).await.unwrap();
    let b = crate::services::tests::fixture::create(&db).await.unwrap();
    let test_db = db.clone();
    let result = tokio::spawn(async move {
    let db = test_db;
    db.execute("UPDATE game.characters SET balance=100 WHERE character_id=$1", &[&a.character]).await.unwrap();
    db.execute("UPDATE game.characters SET balance=0 WHERE character_id=$1", &[&b.character]).await.unwrap();
    let (mut c, _peer) = crate::services::tests::client(db.clone(), a.character).await;
    assert!(c.sde.accounting.iter().any(|entry| entry.id == 10), "donation journal type must be available to GetEntryTypes");
    // Freeze expectations before the first transfer. The dedicated database lock
    // excludes other writers; a transaction retry can consume two more IDs.
    let first: i64 = db.query_one("SELECT last_value AS id FROM game.wallet_journal_journal_id_seq", &[]).await.unwrap().get("id");
    let date = filetime_now();
    let mut plan = Vec::new();
    let reason = "[unterminated:\n\t\"quoted\"\\path";
    let description = "{\"DESC\":\"[unterminated:\\u000a\\u0009\\\"quoted\\\"\\\\path\"}";
    capture::plan_call(&mut plan, "gift", a.character, "account", "GiveCash", json!([b.character,10.0,reason]), capture::scalar("bool", json!(true)));
    capture::plan_call(&mut plan, "personal", a.character, "account", "GetTransactions", json!([1000,null,null,false]), capture::query_row(a.character,b.character,[first,first+8],[date,date+FILETIME_DAY],-10.0,90.0,description));
    let denied_params = json!({"type":"dict","items":[[capture::scalar("text",json!("reason")),{"type":"tuple","items":[capture::scalar("int",json!(UE_LOC)),capture::scalar("text",json!(messages::account::NO_WALLET_DIVISION_ACCESS))]}]]});
    capture::plan_call(&mut plan, "unauthorized", a.character, "account", "GetTransactions", json!([1000,null,null,true]), json!({"type":"error","message":messages::MSG_CRP_ACCESS_DENIED,"params":denied_params}));
    plan.push(json!({"id":"persisted","kind":"state","stream":a.character.to_string(),"observed":{"sender_cents":9000,"recipient_cents":1000,"journal_rows":2}}));
    let mut capture = capture::Capture::freeze(capture::WALLET, "wallet-journal", "services::account::tests::journal::transfer_success_and_refusals_preserve_bilateral_journal", plan);
    let args = [Value::Int(b.character), Value::Float(10.0), Value::unicode(reason)];
    assert_eq!(capture.call(&mut c,"gift","account","GiveCash",&args,None).await.unwrap(), Value::Bool(true));
    assert_eq!(infinity_economy::wallets::balance(&db, a.character).await.unwrap(), IskAmount::from_cents(9000).unwrap());
    assert_eq!(infinity_economy::wallets::balance(&db, b.character).await.unwrap(), IskAmount::from_cents(1000).unwrap());
    let args = [Value::Int(b.character), Value::Float(1000.0)];
    let kwargs = Value::Dict(vec![]);
    let call = Call { request: None, service: "account", method: "GiveCash", args: &args, kwargs: &kwargs, bound: false, bind_params: None };
    assert!(crate::services::dispatch(&mut c, &call).await.is_err());
    assert_eq!(infinity_economy::wallets::balance(&db, a.character).await.unwrap(), IskAmount::from_cents(9000).unwrap());
    assert_eq!(infinity_economy::wallets::balance(&db, b.character).await.unwrap(), IskAmount::from_cents(1000).unwrap());
    let count: i64 = db.query_one("SELECT count(*) AS count FROM game.wallet_journal j JOIN game.wallet_accounts a ON a.account_id=j.account_id WHERE a.owner_id=ANY($1)", &[&vec![a.character,b.character]]).await.unwrap().get("count");
    assert_eq!(count, 2);
    let sent = journal::list(&db, a.character, Some(ACCOUNT_CASH), Period::Since(0)).await.unwrap();
    let received = journal::list(&db, b.character, Some(ACCOUNT_CASH), Period::Since(0)).await.unwrap();
    assert_eq!((sent[0].amount.cents(), received[0].amount.cents()), (-1000, 1000));
    assert_eq!((&sent[0].balance[..], &received[0].balance[..]), ("90.00", "10.00"));
    assert_eq!((sent[0].entry_type_id, received[0].entry_type_id), (10, 10));
    assert_eq!((sent[0].owner1, sent[0].owner2), (a.character, b.character));
    assert_eq!(sent[0].description, description);
    assert_eq!(serde_json::from_str::<serde_json::Value>(&sent[0].description).unwrap()["DESC"], reason);
    let args = [Value::Int(ACCOUNT_CASH.into()), Value::None, Value::None, Value::Bool(false)];
    let result = capture.call(&mut c,"personal","account","GetTransactions",&args,None).await.unwrap();
    let decoded = marshal::loads(&marshal::dumps(&result)).unwrap();
    let rows = decoded.items().unwrap();
    assert_eq!(rows.len(),1);
    assert_eq!(infinity_service::values::value_field(&rows[0],"amount"),Some(&Value::Float(-10.0)));
    assert_eq!(infinity_service::values::value_field(&rows[0],"balance"),Some(&Value::Float(90.0)));
    let args = [Value::Int(ACCOUNT_CASH.into()), Value::None, Value::None, Value::Bool(true)];
    assert!(matches!(capture.call(&mut c,"unauthorized","account","GetTransactions",&args,None).await,Err(CallError::User { .. })));
    capture.state("persisted",json!({"sender_cents":wallets::balance(&db,a.character).await.unwrap().cents(),"recipient_cents":wallets::balance(&db,b.character).await.unwrap().cents(),"journal_rows":count}));
    capture.finish();
    }).await;
    let owners = vec![a.character, b.character];
    db.execute("DELETE FROM game.wallet_journal WHERE account_id IN (SELECT account_id FROM game.wallet_accounts WHERE owner_id=ANY($1))", &[&owners]).await.unwrap();
    db.execute("DELETE FROM game.wallet_accounts WHERE owner_id=ANY($1)", &[&owners]).await.unwrap();
    crate::services::tests::fixture::cleanup(&db, a).await.unwrap();
    crate::services::tests::fixture::cleanup(&db, b).await.unwrap();
    result.unwrap();
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE and external flock"]
async fn corporate_transfer_success_and_refusals_preserve_bilateral_journal() {
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let ceo = crate::services::tests::fixture::create(&db).await.unwrap();
    let member = crate::services::tests::fixture::create(&db).await.unwrap();
    let recipient = crate::services::tests::fixture::create(&db).await.unwrap();
    let corp = crate::services::tests::fixture::create_corporation(&db, ceo.character, 0).await.unwrap();
    let destination = crate::services::tests::fixture::create_corporation(&db, recipient.character, 0).await.unwrap();
    let test_db = db.clone();
    let result = tokio::spawn(async move {
        let db = test_db;
        let from = ACCOUNT_CASH + 1;
        let to = ACCOUNT_CASH + 2;
        crate::services::tests::fixture::assign_corporation(&db, ceo.character, corp, 0).await.unwrap();
        crate::services::tests::fixture::assign_corporation(&db, member.character, corp, infinity_core::consts::ROLE_ACCOUNT_CAN_TAKE_1 << 1).await.unwrap();
        for (owner, key, amount) in [(corp, ACCOUNT_CASH, 50.0_f64), (corp, from, 100.0), (destination, to, 20.0)] {
            db.execute("INSERT INTO game.corp_wallets (corporation_id,account_key,balance) VALUES ($1,$2,$3::float8::numeric) ON CONFLICT (corporation_id,account_key) DO UPDATE SET balance=EXCLUDED.balance", &[&owner, &key, &amount]).await.unwrap();
        }
        db.execute("UPDATE game.characters SET balance=0 WHERE character_id=$1", &[&recipient.character]).await.unwrap();
        let (mut c, _peer) = crate::services::tests::client(db.clone(), member.character).await;
        c.session.apply(vec![("corpid", Value::Int(corp))]);
        assert!(c.sde.accounting.iter().any(|entry| entry.id == 37), "withdrawal journal type must be available to GetEntryTypes");
        let kwargs = Value::dict([("reason", Value::unicode("division: \"payment\"\nnext line"))]);
        let args = [Value::Int(recipient.character), Value::Float(10.0), Value::Int(from.into())];
        let call = Call { request: None, service: "account", method: "GiveCashFromCorpAccount", args: &args, kwargs: &kwargs, bound: false, bind_params: None };
        assert_eq!(crate::services::dispatch(&mut c, &call).await.unwrap(), Value::None);
        let args = [Value::Int(destination), Value::Float(15.0), Value::Int(from.into()), Value::Int(to.into())];
        assert_eq!(crate::services::dispatch(&mut c, &Call { args: &args, ..call }).await.unwrap(), Value::None);
        let args = [Value::Int(recipient.character), Value::Float(1000.0), Value::Int(from.into())];
        let CallError::User { msg, dict } = crate::services::dispatch(&mut c, &Call { args: &args, ..call }).await.unwrap_err() else { panic!("expected insufficient balance") };
        assert_eq!(msg, messages::MSG_NOT_ENOUGH_MONEY);
        assert_eq!(dict, vec![("balance".into(), Value::Float(75.0)), ("amount".into(), Value::Float(1000.0))]);
        let args = [Value::Int(recipient.character), Value::Float(1.0), Value::Int(ACCOUNT_CASH.into())];
        let CallError::User { msg, dict } = crate::services::dispatch(&mut c, &Call { args: &args, ..call }).await.unwrap_err() else { panic!("expected unauthorized refusal") };
        assert_eq!(msg, messages::MSG_CUSTOM_NOTIFY);
        assert_eq!(dict, vec![("notify".into(), Value::unicode(messages::DEPARTMENT_WALLET_WITHDRAW_UNAUTHORIZED))]);
        assert_eq!(corp_balance(&db, corp, from).await.unwrap(), IskAmount::from_cents(7500).unwrap());
        assert_eq!(corp_balance(&db, corp, ACCOUNT_CASH).await.unwrap(), IskAmount::from_cents(5000).unwrap());
        assert_eq!(corp_balance(&db, destination, to).await.unwrap(), IskAmount::from_cents(3500).unwrap());
        assert_eq!(infinity_economy::wallets::balance(&db, recipient.character).await.unwrap(), IskAmount::from_cents(1000).unwrap());
        let count: i64 = db.query_one("SELECT count(*) AS count FROM game.wallet_journal j JOIN game.wallet_accounts a ON a.account_id=j.account_id WHERE a.owner_id=ANY($1)", &[&vec![corp, destination, recipient.character]]).await.unwrap().get("count");
        assert_eq!(count, 4);
        let sent = journal::list(&db, corp, Some(from), Period::Since(0)).await.unwrap();
        assert_eq!(sent.len(), 2);
        assert_eq!((&sent[0].balance[..], &sent[1].balance[..]), ("75.00", "90.00"));
        assert_eq!((sent[0].amount.cents(), sent[1].amount.cents()), (-1500, -1000));
        assert!(sent.iter().all(|row| row.entry_type_id == 37));
        assert!(sent.iter().all(|row| row.reference_id == member.character));
        for row in &sent {
            assert_eq!(serde_json::from_str::<serde_json::Value>(&row.description).unwrap()["DESC"], "division: \"payment\"\nnext line");
        }
        let received = journal::list(&db, destination, Some(to), Period::Since(0)).await.unwrap();
        assert_eq!((received[0].amount.cents(), &received[0].balance[..]), (1500, "35.00"));
        let args = [Value::Int(from.into()), Value::None, Value::None, Value::Bool(true)];
        let query = Call { method: "GetTransactions", args: &args, ..call };
        let value = crate::services::dispatch(&mut c, &query).await.unwrap();
        let decoded = marshal::loads(&marshal::dumps(&value)).unwrap();
        let rows = decoded.items().unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(infinity_service::values::value_field(&rows[0], "balance"), Some(&Value::Float(75.0)));
        assert_eq!(infinity_service::values::value_field(&rows[1], "balance"), Some(&Value::Float(90.0)));
        assert!(rows.iter().all(|row| infinity_service::values::value_field(row, "referenceID") == Some(&Value::Int(member.character))));
    }).await;
    let owners = vec![corp, destination, recipient.character];
    db.execute("DELETE FROM game.wallet_journal WHERE account_id IN (SELECT account_id FROM game.wallet_accounts WHERE owner_id=ANY($1))", &[&owners]).await.unwrap();
    db.execute("DELETE FROM game.wallet_accounts WHERE owner_id=ANY($1)", &[&owners]).await.unwrap();
    db.execute("DELETE FROM game.corp_wallets WHERE corporation_id=ANY($1)", &[&vec![corp, destination]]).await.unwrap();
    crate::services::tests::fixture::cleanup_corporation(&db, corp, &[ceo.character, member.character], 0).await.unwrap();
    crate::services::tests::fixture::cleanup_corporation(&db, destination, &[recipient.character], 0).await.unwrap();
    crate::services::tests::fixture::cleanup(&db, recipient).await.unwrap();
    crate::services::tests::fixture::cleanup(&db, member).await.unwrap();
    crate::services::tests::fixture::cleanup(&db, ceo).await.unwrap();
    result.unwrap();
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL and external flock"]
async fn rolling_period_includes_exact_lower_bound() {
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    db.transaction(|tx, _: &mut ()| Box::pin(async move {
        let owner = -8_861_203_017_i64;
        tx.execute("INSERT INTO game.corp_wallets (corporation_id,account_key,balance) VALUES ($1,$2,100)", &[&owner, &ACCOUNT_CASH]).await?;
        let account = infinity_storage::dao::wallets::accounts::ensure(tx, owner, ACCOUNT_CASH).await?;
        let boundary = filetime_now() - 30 * FILETIME_DAY;
        for date in [boundary - 1, boundary, boundary + 1] {
            journal::append(tx, account.id, IskAmount::from_cents(100).unwrap(), &journal::Entry { actor_id: owner, entry_type_id: infinity_core::consts::REF_MARKET_TRANSACTION, owner_id1: owner, owner_id2: 42, reference_id: 55, created_at: date, description: "", market_transaction_id: None, order_id: None, side: 1 }).await.map_err(|e| infinity_storage::Error::Progress(e.into()))?;
        }
        let rows = journal::list(tx, owner, Some(ACCOUNT_CASH), Period::Since(boundary)).await.map_err(|e| infinity_storage::Error::Progress(e.into()))?;
        assert_eq!(rows.len(), 2);
        assert!(rows.iter().any(|row| row.date == boundary));
        tx.execute("DELETE FROM game.wallet_journal WHERE account_id=$1", &[&account.id]).await?;
        tx.execute("DELETE FROM game.wallet_accounts WHERE account_id=$1", &[&account.id]).await?;
        tx.execute("DELETE FROM game.corp_wallets WHERE corporation_id=$1 AND account_key=$2", &[&owner, &ACCOUNT_CASH]).await?;
        Ok::<(), infinity_storage::Error>(())
    }), |(), ()| async { Ok(()) }).await.unwrap();
}
