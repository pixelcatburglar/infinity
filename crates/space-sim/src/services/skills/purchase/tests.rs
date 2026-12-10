//! Real purchase entry, transactional settlement, refusal and notification coverage.
use infinity_core::time::filetime_now;
use super::*;
use infinity_core::{consts::{ACCOUNT_CASH, CATEGORY_SKILL, GROUP_CLOUD_COMPUTING, GROUP_SHIP_ADAPTION, GROUP_CHARACTER_ENHANCEMENT, TYPE_LIST_SKILLS_AVAILABLE_FOR_PURCHASE, OWNER_UNOWNED}, messages};
use infinity_service::call::db_err;
use infinity_social::skills::purchase::purchase_tx;
use infinity_storage::dao::{skills::{history, training}, wallets::characters};
use crate::{db::outbox::{Effect, Notification}, lua::events::GameEvent, services::tests::{client, fixture}};
use std::{collections::BTreeMap, sync::Arc};

/// eve/common/lib/appConst.py: refSkillPurchase, observed through the wallet journal.
const REF_SKILL_PURCHASE: i32 = 141;
/// Client appConst.py skillbook injection history event.
const INJECTED: i32 = 56;
use std::sync::atomic::{AtomicBool, Ordering};

mod display_cap;
mod journal;

async fn history_fingerprint(db: &crate::db::Db, character: i64) -> String {
    db.query_one("SELECT COALESCE(string_agg(row_to_json(h)::text, '' ORDER BY history_id), '') AS state FROM game.skill_history h WHERE character_id=$1", &[&character]).await.unwrap().get("state")
}

/// Select fixtures from the published SDE catalogue, independently of purchase execution.
/// characterskills/common/purchase.py charges the base price plus 30%, rounded to cents.
fn observed_prices(sde: &infinity_sde::Sde) -> BTreeMap<i32, f64> {
    sde.types.iter().filter(|ty| {
        ty.category_id == Some(CATEGORY_SKILL) && ty.published == Some(true)
            && !ty.group_id.is_some_and(|group| [GROUP_CLOUD_COMPUTING, GROUP_SHIP_ADAPTION, GROUP_CHARACTER_ENHANCEMENT].contains(&group))
            && sde.typelists.contains(TYPE_LIST_SKILLS_AVAILABLE_FOR_PURCHASE, ty.type_id, ty.group_id, ty.category_id)
    }).filter_map(|ty| {
        let base = ty.base_price?;
        (base.is_finite() && base >= 0.0 && base < 1_000_000_000.0)
            .then_some((ty.type_id, (base * 1.3 * 100.0).round() / 100.0))
    }).collect()
}


#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL pointing to an initialized dedicated test database with SDE"]
async fn normalized_total_debits_exact_balance_and_zero_has_no_effects() {
    crate::tests::init_config();
    let _market = infinity_economy::market::lock().await;
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let f = fixture::create(&db).await.unwrap();
    let balance = 0.3_f64;
    db.execute("UPDATE game.characters SET balance=$2::float8::numeric WHERE character_id=$1", &[&f.character, &balance]).await.unwrap();
    let effects = db.transaction(|tx, outbox: &mut Outbox<OnlineChanged>| {
        Box::pin(async move { infinity_economy::wallets::debit(tx, outbox, f.character, infinity_core::isk::IskAmount::ZERO).await })
    }, |(), outbox| async move { Ok::<_, CallError>(outbox.into_entries()) }).await.unwrap();
    assert!(effects.is_empty());
    assert_eq!(characters::balance(&db, f.character).await.unwrap(), infinity_core::isk::IskAmount::from_cents(30).unwrap());
    let _effects = db.transaction(|tx, outbox: &mut Outbox<OnlineChanged>| {
        Box::pin(async move { infinity_economy::wallets::debit(tx, outbox, f.character, infinity_core::isk::IskAmount::from_cents(30).unwrap()).await })
    }, |(), outbox| async move { Ok::<_, CallError>(outbox.into_entries()) }).await.unwrap();
    assert_eq!(characters::balance(&db, f.character).await.unwrap(), infinity_core::isk::IskAmount::ZERO);
    assert!(crate::db::outbox::tests::wallet_events(&db, f.character).await.iter().any(|event| matches!(event, GameEvent::WalletChanged { owner_id, account_key, balance, delta } if *owner_id == f.character && *account_key == ACCOUNT_CASH && *balance == infinity_core::isk::IskAmount::ZERO && *delta == infinity_core::isk::IskAmount::from_cents(-30).unwrap())));
    fixture::cleanup(&db, f).await.unwrap();
}


#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL pointing to an initialized dedicated test database with SDE"]
async fn purchase_settlement_and_rollback() {
    crate::tests::init_config();
    let _market = infinity_economy::market::lock().await;
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let f = fixture::create(&db).await.unwrap();
    let scenario = crate::tests::catch_scenario(async {
    let (c, _peer) = client(db.clone(), f.character).await;
    let sde = c.sde.clone();
    let fences = crate::services::effects::online::capture_online_fences(&c.world, &[f.character]).await;
    let catalog = observed_prices(&c.sde);
    let dependent = *catalog.iter().find(|(id, price)| **price > 0.0 && infinity_social::skills::requirements::requirements(&sde, **id).any(|(_, level)| level > 0)).expect("purchasable skill with prerequisites").0;
    let other = *catalog.iter().find(|(id, price)| **id != dependent && **price > 0.0).expect("second purchasable skill").0;
    let mut ids = vec![i64::from(dependent), i64::from(other)];
    ids.sort_unstable_by(|a, b| b.cmp(a));
    let prices: BTreeMap<_, _> = ids.iter().map(|id| (*id as i32, catalog[&(*id as i32)])).collect();
    let total = infinity_economy::market::round2(prices.values().sum());
    let funded = total + 100.0;
    let before = fixture::skill_fingerprint(&db, f.character).await.unwrap();
    let now = filetime_now();
    let dispatched = Arc::new(AtomicBool::new(false));
    characters::set(&db, f.character, infinity_core::isk::IskAmount::ZERO).await.unwrap();
    let history_before = history_fingerprint(&db, f.character).await;
    let flag = Arc::new(AtomicBool::new(false));
    let dispatched_refusal = flag.clone();
    let refused: Result<Value, CallError> = db.transaction(|tx, outbox: &mut Outbox<OnlineChanged>| {
        let sde = sde.clone(); let ids = ids.clone(); let fences = fences.clone();
        Box::pin(async move { purchase_tx(tx, outbox, &sde, &fences, f.character, &ids, filetime_now()).await })
    }, |value, _| async move { dispatched_refusal.store(true, Ordering::SeqCst); Ok(value) }).await;
    assert!(matches!(refused, Err(CallError::User { msg, dict }) if msg == messages::MSG_NOT_ENOUGH_MONEY && dict == vec![("balance".into(), Value::Float(0.0)), ("amount".into(), Value::Float(total))]));
    assert!(!flag.load(Ordering::SeqCst));
    assert_eq!(characters::balance(&db, f.character).await.unwrap(), infinity_core::isk::IskAmount::ZERO);
    assert_eq!(before, fixture::skill_fingerprint(&db, f.character).await.unwrap());
    assert_eq!(history_fingerprint(&db, f.character).await, history_before);
    assert!(history::list(&db, f.character, 50).await.unwrap().is_empty());
    db.execute("UPDATE game.characters SET balance=$2::float8::numeric WHERE character_id=$1", &[&f.character, &funded]).await.unwrap();
    let flag = dispatched.clone();
    let failed: Result<(), CallError> = db.transaction(|tx, outbox: &mut Outbox<OnlineChanged>| {
        let sde = sde.clone(); let ids = ids.clone(); let fences = fences.clone();
        Box::pin(async move {
            purchase_tx(tx, outbox, &sde, &fences, f.character, &ids, now).await?;
            tx.query_one("SELECT 1 / 0", &[]).await.map_err(|e| db_err(infinity_storage::Error::from(e)))?;
            Ok(())
        })
    }, |(), _| async move { flag.store(true, Ordering::SeqCst); Ok(()) }).await;
    fixture::assert_division_by_zero(failed);
    assert!(!dispatched.load(Ordering::SeqCst));
    assert_eq!(before, fixture::skill_fingerprint(&db, f.character).await.unwrap());
    assert_eq!(characters::balance(&db, f.character).await.unwrap(), infinity_core::isk::IskAmount::from_isk(funded).unwrap());
    assert!(history::list(&db, f.character, 50).await.unwrap().is_empty());
    let (result, effects) = db.transaction(|tx, outbox: &mut Outbox<OnlineChanged>| {
        let sde = sde.clone(); let ids = ids.clone(); let fences = fences.clone();
        Box::pin(async move { purchase_tx(tx, outbox, &sde, &fences, f.character, &ids, now).await })
    }, |result, outbox| async move { Ok::<_, CallError>((result, outbox.into_entries())) }).await.unwrap_or_else(|_| panic!("purchase failed"));
    assert_eq!(result, Value::list(ids.iter().copied().map(Value::Int)));
    assert_eq!(marshal::loads(&marshal::dumps(&result)).unwrap(), result);
    assert_eq!(characters::balance(&db, f.character).await.unwrap(), infinity_core::isk::IskAmount::from_cents(10_000).unwrap());
    let skills = training::current(&db, f.character).await.unwrap();
    assert_eq!(skills.len(), 2);
    assert!(skills.iter().all(|skill| skill.level == 0 && skill.skill_points == 0));
    let history = history::list(&db, f.character, 50).await.unwrap();
    assert_eq!(history.len(), 2);
    assert!(history.iter().all(|entry| entry.event_type_id == INJECTED && entry.absolute_points == 0));
    let expected_balance = characters::balance(&db, f.character).await.unwrap();
    let mut running = infinity_core::isk::IskAmount::from_isk(funded).unwrap();
    let mut expected_events = Vec::new();
    let mut expected_notices = Vec::new();
    for price in prices.values().filter(|price| **price > 0.0) {
        let amount = infinity_core::isk::IskAmount::from_isk(*price).unwrap();
        running = running.checked_sub(amount).unwrap();
        expected_events.push((running, amount.checked_neg().unwrap()));
        expected_notices.push(vec![Value::str("cash"), Value::Int(f.character), Value::Float(running.client_isk(infinity_core::isk::personal_client_cap()))]);
    }
    let events: Vec<_> = crate::db::outbox::tests::wallet_events(&db, f.character).await.into_iter().filter_map(|event| match event { GameEvent::WalletChanged { owner_id, account_key, balance, delta } if owner_id == f.character && account_key == ACCOUNT_CASH => Some((balance, delta)), _ => None }).collect();
    let notices: Vec<_> = effects.iter().filter_map(|effect| match effect { Effect::Notification(Notification::Pilot { char_id, event, args }) if *char_id == f.character && event == "OnAccountChange" => Some(args.clone()), _ => None }).collect();
    assert_eq!(events, expected_events);
    assert_eq!(notices, expected_notices);
    assert_eq!(infinity_core::isk::IskAmount::from_cents(events.iter().map(|(_, delta)| fixture::isk_cents(*delta)).sum()).unwrap(), infinity_core::isk::IskAmount::from_isk(total).unwrap().checked_neg().unwrap());
    assert_eq!(running, expected_balance);
    assert!(effects.iter().any(|effect| matches!(effect, Effect::Notification(Notification::Pilot { char_id, event, args }) if *char_id == f.character && event == crate::client::BRAIN_REFRESH && args.is_empty())));
    let expected_infos = Value::Dict(skills.iter().map(|skill| (Value::Int(i64::from(skill.type_id)), infinity_social::skills::view::incremental_skill_info(&sde, skill.type_id, Some(0), Some(0), None, now))).collect());
    assert!(effects.iter().any(|effect| matches!(effect, Effect::Notification(Notification::Pilot { char_id, event, args }) if *char_id == f.character && event == "OnServerSkillsChanged" && *args == vec![expected_infos.clone(), Value::None, Value::Int(now)])));
    let before = fixture::skill_fingerprint(&db, f.character).await.unwrap();
    let hidden = sde.types.iter().find(|ty| ty.category_id == Some(CATEGORY_SKILL) && ty.group_id.is_some_and(|group| [GROUP_CLOUD_COMPUTING, GROUP_SHIP_ADAPTION, GROUP_CHARACTER_ENHANCEMENT].contains(&group))).expect("hidden skill in SDE").type_id;
    let not_listed = sde.types.iter().find(|ty| ty.category_id == Some(CATEGORY_SKILL) && !sde.typelists.contains(TYPE_LIST_SKILLS_AVAILABLE_FOR_PURCHASE, ty.type_id, ty.group_id, ty.category_id)).expect("unlisted skill in SDE").type_id;
    let mut unavailable_types = vec![hidden, not_listed];
    if let Some(ty) = sde.types.iter().find(|ty| ty.category_id == Some(CATEGORY_SKILL) && ty.published != Some(true)) { unavailable_types.push(ty.type_id); }
    if let Some(ty) = sde.types.iter().find(|ty| ty.category_id == Some(CATEGORY_SKILL) && ty.base_price.is_none()) { unavailable_types.push(ty.type_id); }
    for id in unavailable_types {
        for (request, expected, argument, bad) in [
            (vec![i64::from(id)], messages::MSG_SKILL_UNAVAILABLE_FOR_PURCHASE, "type", i64::from(id)),
            (vec![i64::from(id), i64::MAX], messages::MSG_ITEM_NOT_A_SKILL, "skillName", i64::MAX),
            (vec![ids[0], i64::from(id)], messages::MSG_SKILL_UNAVAILABLE_FOR_PURCHASE, "type", i64::from(id)),
        ] {
            let flag = Arc::new(AtomicBool::new(false));
            let dispatched = flag.clone();
            let result: Result<Value, CallError> = db.transaction(|tx, outbox: &mut Outbox<OnlineChanged>| {
                let sde = sde.clone(); let request = request.clone(); let fences = fences.clone();
                Box::pin(async move { purchase_tx(tx, outbox, &sde, &fences, f.character, &request, now).await })
            }, |value, _| async move { dispatched.store(true, Ordering::SeqCst); Ok(value) }).await;
            assert!(matches!(result, Err(CallError::User { msg, dict }) if msg == expected && dict == vec![(argument.into(), Value::Int(bad))]));
            assert!(!flag.load(Ordering::SeqCst));
        }
    }
    let history_before = history_fingerprint(&db, f.character).await;
    let balance_before = characters::balance(&db, f.character).await.unwrap();
    let flag = Arc::new(AtomicBool::new(false));
    let dispatched_refusal = flag.clone();
    let failed: Result<Value, CallError> = db.transaction(|tx, outbox: &mut Outbox<OnlineChanged>| {
        let sde = sde.clone(); let ids = ids.clone(); let fences = fences.clone();
        Box::pin(async move { purchase_tx(tx, outbox, &sde, &fences, f.character, &ids, now).await })
    }, |value, _| async move { dispatched_refusal.store(true, Ordering::SeqCst); Ok(value) }).await;
    assert!(matches!(failed, Err(CallError::User { msg, dict }) if msg == messages::MSG_CHARACTER_ALREADY_KNOWS_SKILL && dict == vec![("skillName".into(), Value::Int(ids[0]))]));
    assert!(!flag.load(Ordering::SeqCst));
    assert_eq!(characters::balance(&db, f.character).await.unwrap(), balance_before);
    assert_eq!(history_fingerprint(&db, f.character).await, history_before);
    assert_eq!(before, fixture::skill_fingerprint(&db, f.character).await.unwrap());
    }).await;
    crate::scheduler::cancel(&db, &format!("{}:{}", infinity_social::skills::completion::KIND, f.character)).await.unwrap();
    db.execute("DELETE FROM game.skill_history WHERE character_id=$1", &[&f.character]).await.unwrap();
    fixture::cleanup(&db, f).await.unwrap();
    if let Err(panic) = scenario { std::panic::resume_unwind(panic); }
}

#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL pointing to an initialized dedicated test database with SDE"]
async fn bound_route_empty_and_purchase_roundtrip() {
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let f = fixture::create(&db).await.unwrap();
    let (mut c, _peer) = client(db.clone(), f.character).await;
    let catalog = observed_prices(&c.sde);
    let (&skill, &price) = catalog.iter().find(|(_, price)| **price > 0.0).expect("purchasable skill");
    let funded = price + 100.0;
    db.execute("UPDATE game.characters SET balance=$2::float8::numeric WHERE character_id=$1", &[&f.character, &funded]).await.unwrap();
    let before = fixture::skill_fingerprint(&db, f.character).await.unwrap();
    let history_before = history_fingerprint(&db, f.character).await;
    let job = format!("{}:{}", infinity_social::skills::completion::KIND, f.character);
    let jobs_before: i64 = db.query_one("SELECT count(*) AS n FROM game.jobs WHERE job_id=$1", &[&job]).await.unwrap().get("n");
    let kwargs = Value::None;
    let empty = [Value::list([])];
    let call = infinity_service::call::Call { request: None, service: super::super::SKILL_HANDLER, method: "PurchaseSkills", args: &empty, kwargs: &kwargs, bound: true, bind_params: None };
    let result = super::super::dispatch(&mut c, &call).await.unwrap().unwrap();
    assert_eq!(result, Value::list([]));
    assert_eq!(marshal::loads(&marshal::dumps(&result)).unwrap(), result);
    assert_eq!(fixture::skill_fingerprint(&db, f.character).await.unwrap(), before);
    assert_eq!(history_fingerprint(&db, f.character).await, history_before);
    assert_eq!(characters::balance(&db, f.character).await.unwrap(), infinity_core::isk::IskAmount::from_isk(funded).unwrap());
    assert_eq!(db.query_one("SELECT count(*) AS n FROM game.jobs WHERE job_id=$1", &[&job]).await.unwrap().get::<_, i64>("n"), jobs_before);
    let args = [Value::list([Value::Int(i64::from(skill))])];
    let call = infinity_service::call::Call { args: &args, ..call };
    let result = super::super::dispatch(&mut c, &call).await.unwrap().unwrap();
    assert_eq!(result, Value::list([Value::Int(i64::from(skill))]));
    assert_eq!(marshal::loads(&marshal::dumps(&result)).unwrap(), result);
    assert!(training::current(&db, f.character).await.unwrap().iter().any(|row| row.type_id == skill && row.level == 0 && row.skill_points == 0));
    assert_eq!(characters::balance(&db, f.character).await.unwrap(), infinity_core::isk::IskAmount::from_cents(10_000).unwrap());
    crate::scheduler::cancel(&db, &format!("{}:{}", infinity_social::skills::completion::KIND, f.character)).await.unwrap();
    db.execute("DELETE FROM game.skill_history WHERE character_id=$1", &[&f.character]).await.unwrap();
    fixture::cleanup(&db, f).await.unwrap();
}
