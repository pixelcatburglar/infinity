//! Three isolated player flows through the production TCP agent service.
use super::*;
use crate::{db::Db, services::tests::{client, fixture}};
use infinity_core::consts::{FILETIME_DAY, FLAG_HANGAR};
use infinity_storage::dao::{characters::standings, skills::training};
use serde_json::{json, Value as Json};
mod transport;
use transport::Rig;

fn refused(result: Result<(), CallError>, expected: &str) {
    match result {
        Err(CallError::User { dict, .. }) => assert_eq!(dict, vec![("notify".into(), Value::unicode(expected))]),
        result => panic!("expected research refusal {expected}: {result:?}"),
    }
}

async fn funded_fixture(db: &Db) -> fixture::Fixture {
    let f = fixture::create(db).await.unwrap();
    infinity_storage::dao::wallets::characters::set(db, f.character,
        infinity_core::isk::IskAmount::from_whole_isk(1_000_000).unwrap()).await.unwrap();
    f
}

async fn train(c: &Client, me: i64, skill: i32, level: i32) {
    let rank = c.sde.types.attribute(skill, infinity_core::consts::dogma::ATTR_SKILL_TIME_CONSTANT).unwrap();
    training::set_level(&c.db, me, skill, level, infinity_social::skills::formulas::sp_for_level(rank, i64::from(level))).await.unwrap();
}
async fn standing(c: &Client, me: i64, a: &Agent, values: [f64; 3]) {
    for (id, value) in [a.faction_id, a.corp_id, a.id].into_iter().zip(values) {
        standings::set(&c.db, me, id, value).await.unwrap();
    }
}
fn select(c: &Client, level: i64) -> Agent {
    *super::super::agents().values().filter(|a| a.type_id == AGENT_TYPE_RESEARCH && a.level == level
        && !c.sde.missions.research.skills(a.id).is_empty() && c.sde.map.station(a.station_id).is_some())
        .min_by_key(|a| a.id).expect("loaded research agent")
}
async fn setup(db: &Db, f: fixture::Fixture, level: i64) -> (Client, tokio::net::TcpStream, Agent, i32) {
    let (mut c, peer) = client(db.clone(), f.character).await;
    c.login.user_id = f.account; c.login.client_id = f.account; c.login.session_id = f.account;
    c.session.sid = f.account;
    let a = select(&c, level);
    let skill = c.sde.missions.research.skills(a.id)[0];
    standing(&c, f.character, &a, [10.0; 3]).await;
    train(&c, f.character, skill, 5).await;
    (c, peer, a, skill)
}
async fn start_at(c: &mut Client, a: &Agent, skill: i32, now: i64) {
    let (db, sde, me) = (c.db.clone(), c.sde.clone(), c.session.int("charid").unwrap());
    business::start(&db, &sde, me, a, skill, move || now, |v, outbox: crate::db::outbox::Outbox|
        std::future::ready(crate::db::outbox::dispatch_client(v, outbox, c))).await.unwrap();
}
async fn cleanup(db: &Db, f: fixture::Fixture) {
    // The shared fixture predates research; remove this feature's owned rows first.
    for row in infinity_storage::dao::missions::research::list(db, f.character).await.unwrap() {
        let a = super::super::agent(row.agent_id).unwrap();
        business::cancel(db, f.character, a, |v, _: crate::db::outbox::Outbox| async move { Ok(v) }).await.unwrap();
    }
    standings::clear(db, f.character).await.unwrap();
    fixture::cleanup(db, f).await.unwrap();
    assert_eq!(fixture::remaining(db, f).await.unwrap(), 0);
}
fn opts(v: &Value) -> &[Value] { v.items().unwrap()[0].items().unwrap()[1].items().unwrap() }
fn button(v: &Value, b: i64) -> i64 {
    opts(v).iter().find_map(|v| { let v = v.items()?; (v[1].as_int() == Some(b)).then(|| v[0].as_int().unwrap()) }).expect("dialogue button")
}
fn link(v: &Value, index: usize) -> i64 {
    let v = opts(v)[index].items().unwrap(); assert!(v[1].as_text().is_some()); v[0].as_int().unwrap()
}
fn journal_row<'a>(v: &'a Value, a: &Agent, skill: i32) -> &'a [Value] {
    let rows = v.items().unwrap(); assert_eq!(rows.len(), 2);
    let rows = rows[1].items().unwrap(); assert_eq!(rows.len(), 1);
    let row = rows[0].items().unwrap(); assert_eq!(row.len(), 7);
    assert_eq!(row[0].as_int(), Some(a.id)); assert_eq!(row[1].as_int(), Some(i64::from(skill)));
    assert!(matches!(row[2], Value::Float(_)) && matches!(row[3], Value::Float(_)));
    assert_eq!(row[4].as_int(), Some(a.level)); assert_eq!(row[5].as_int(), Some(0));
    assert_eq!(row[6].as_int(), Some(a.station_id)); row
}
async fn facts(db: &Db, me: i64, a: &Agent) -> Json {
    let rows = infinity_storage::dao::missions::research::list(db, me).await.unwrap();
    let p = rows.iter().find(|p| p.agent_id == a.id);
    let wallet = infinity_storage::dao::wallets::characters::balance(db, me).await.unwrap();
    let sde = crate::tests::shared_sde(db).await;
    let datacore = sde.missions.research.datacore(p.unwrap().skill_type_id).unwrap();
    use infinity_storage::dao::{items::loading::{load_items, ItemQuery}, wallets::journal};
    let cores = load_items(db, ItemQuery::OwnerLocationFlagTypeStackAscending(me, a.station_id, FLAG_HANGAR, datacore)).await.unwrap();
    let quantity: i64 = cores.iter().map(|item| item.quantity).sum();
    let refs: Vec<i32> = journal::list(db, me, None, journal::Period::Since(0)).await.unwrap().iter().map(|entry| entry.entry_type_id).collect();
    json!({"wallet_cents":fixture::isk_cents(wallet),"datacores":quantity,"journal_ref_types":refs,
        "points":p.map_or(0.0,|p| p.accrued_points),"rate":p.map_or(0.0,|p| p.points_per_day)})
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE"]
async fn research_main_flow() {
    crate::tests::init_config();
    let db = Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let f = funded_fixture(&db).await;
    let test_db = db.clone();
    let result = tokio::spawn(async move {
        let (c, peer, a, skill) = setup(&test_db, f, 4).await;
        assert_eq!(c.sde.missions.research.agents().len(), 244);
        assert_eq!(c.sde.missions.research.datacores().len(), 17);
        for agent in c.sde.missions.research.agents() {
            assert!(!agent.skills.contains(&11487) && !agent.skills.contains(&11858));
        }
        let mut r = Rig::new(c, peer, a, "research_main_flow").await;
        let hello = r.action("greeting", None).await.unwrap();
        let fields = r.action("start_fields", Some(button(&hello, BTN_START))).await.unwrap();
        r.action("started", Some(link(&fields, 0))).await.unwrap();
        // Advance only the canonical business clock, never persisted point/time SQL.
        r.close().await;
        let (mut c, peer, _, _) = setup(&test_db, f, 4).await;
        let (db, sde) = (c.db.clone(), c.sde.clone());
        let advance = filetime_now() + FILETIME_DAY * 10;
        business::buy(&db, &sde, f.character, &a, 1, move || advance,
            |v, outbox: crate::db::outbox::Outbox| std::future::ready(crate::db::outbox::dispatch_client(v, outbox, &mut c))).await.unwrap();
        r.reconnect(c, peer).await;
        let info = r.call("info", "GetInfoServiceDetails", true, vec![]).await.unwrap();
        let service = &infinity_service::values::value_field(&info, "services").unwrap().items().unwrap()[0];
        assert_eq!(infinity_service::values::value_field(service, "agentServiceType").unwrap().as_text().as_deref(), Some("research"));
        assert!(infinity_service::values::value_field(service, "researchData").unwrap().get("points").is_some());
        for (id, bound) in [("journal_unbound", false), ("journal_bound", true)] {
            journal_row(&r.call(id, "GetMyJournalDetails", bound, vec![]).await.unwrap(), &a, skill);
        }
        let menu = r.action("buy_menu", Some(ACT_BUY)).await.unwrap();
        assert_eq!(opts(&menu).len(), 2);
        let before = facts(&test_db, f.character, &a).await;
        r.action("buy_one", Some(link(&menu, 0))).await.unwrap();
        let after = facts(&test_db, f.character, &a).await;
        assert_eq!(after["datacores"].as_i64().unwrap(), before["datacores"].as_i64().unwrap() + 1);
        assert_eq!(before["wallet_cents"].as_i64().unwrap() - after["wallet_cents"].as_i64().unwrap(), 1_000_000);
        assert!((before["points"].as_f64().unwrap() - after["points"].as_f64().unwrap() - 50.0).abs() < 0.0001);
        assert_eq!(*r.datacore_balances.last().unwrap(), after["wallet_cents"].as_i64().unwrap() as f64 / 100.0);
        let menu = r.action("buy_all_menu", Some(ACT_BUY)).await.unwrap();
        let count = business::affordable(after["points"].as_f64().unwrap());
        r.action("buy_all", Some(link(&menu, 1))).await.unwrap();
        let settled = facts(&test_db, f.character, &a).await;
        assert_eq!(settled["datacores"].as_i64().unwrap() - after["datacores"].as_i64().unwrap(), count);
        assert_eq!(after["wallet_cents"].as_i64().unwrap() - settled["wallet_cents"].as_i64().unwrap(), count * 1_000_000);
        assert!((after["points"].as_f64().unwrap() - settled["points"].as_f64().unwrap() - count as f64 * 50.0).abs() < 0.0001);
        assert!(settled["journal_ref_types"].as_array().unwrap().contains(&json!(112)));
        assert_eq!(*r.datacore_balances.last().unwrap(), settled["wallet_cents"].as_i64().unwrap() as f64 / 100.0);
        r.state("settled", settled);
        let prompt = r.action("cancel_prompt", Some(ACT_CANCEL)).await.unwrap();
        assert_eq!(opts(&prompt).len(), 2);
        r.action("cancel_no", Some(button(&prompt, BTN_NO))).await.unwrap();
        assert!(r.action("forged_yes", Some(ACT_YES)).await.is_err());
        r.action("cancel_prompt_again", Some(ACT_CANCEL)).await.unwrap();
        r.action("cancel_yes", Some(ACT_YES)).await.unwrap();
        let journal = r.call("journal_cancelled", "GetMyJournalDetails", false, vec![]).await.unwrap();
        assert!(journal.items().unwrap()[1].items().unwrap().is_empty());
        r.finish().await;
    }).await;
    cleanup(&db, f).await;
    assert!(result.is_ok(), "research main flow failed: {result:?}");
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE"]
async fn research_remote_assets_and_lazy_cold_recovery() {
    crate::tests::init_config();
    let db = Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let f = funded_fixture(&db).await; let test_db = db.clone();
    let result = tokio::spawn(async move {
        let (mut c, peer, a, skill) = setup(&test_db, f, 4).await;
        let remote = c.sde.map.stations().find(|s| s.station_id != a.station_id).unwrap().station_id;
        c.session.apply(vec![("stationid", Value::Int(remote))]);
        let now = filetime_now(); start_at(&mut c, &a, skill, now - FILETIME_DAY * 2).await;
        let p = business::view(&c.db, &c.sde, f.character, &a, move || now).await.unwrap().unwrap();
        assert!((p.points - p.points_per_day * 2.0).abs() < 0.0001);
        let mut r = Rig::new(c, peer, a, "research_remote_assets_and_lazy_cold_recovery").await;
        r.action("remote_buy", Some(ACT_BUY_ONE)).await.unwrap();
        let before = facts(&test_db, f.character, &a).await;
        assert_eq!(before["datacores"], 1);
        r.state("restart_before", before.clone()); r.close().await;
        let (mut c, peer) = client(test_db.clone(), f.character).await;
        c.sde = std::sync::Arc::new(crate::sde::load(&test_db).await.unwrap());
        c.login.user_id = f.account; c.login.client_id = f.account; c.session.sid = f.account;
        r.reconnect(c, peer).await;
        let journal = r.call("cold_journal", "GetMyJournalDetails", false, vec![]).await.unwrap();
        let row = journal_row(&journal, &a, skill);
        assert!(row[3].as_float().unwrap() >= before["points"].as_f64().unwrap());
        r.state("restart_after", facts(&test_db, f.character, &a).await);
        r.finish().await;
    }).await;
    cleanup(&db, f).await; assert!(result.is_ok(), "research cold flow failed: {result:?}");
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE"]
async fn research_refusals_are_atomic() {
    crate::tests::init_config();
    let db = Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let f = funded_fixture(&db).await; let test_db = db.clone();
    let result = tokio::spawn(async move {
        let (mut c, peer, a, skill) = setup(&test_db, f, 4).await;
        let low = select(&c, 1);
        let low_skill = c.sde.missions.research.skills(low.id)[0];
        train(&c, f.character, low_skill, 5).await;
        for values in [[-2.0, 10.0, 10.0], [-1.1; 3]] {
            standing(&c, f.character, &low, values).await;
            refused(business::start(&c.db, &c.sde, f.character, &low, low_skill, filetime_now, |v, _: crate::db::outbox::Outbox| async move { Ok(v) }).await, text::STANDING_REQUIRED);
        }
        standing(&c, f.character, &a, [10.0, 2.99, 10.0]).await;
        let attempt = |c: &Client| { let db=c.db.clone();let sde=c.sde.clone();async move {
            business::start(&db, &sde, f.character, &a, skill, filetime_now, |v, _: crate::db::outbox::Outbox| async move { Ok(v) }).await
        }};
        refused(attempt(&c).await, text::STANDING_REQUIRED);
        standing(&c, f.character, &a, [10.0, 3.0, 10.0]).await;
        train(&c, f.character, skill, 3).await; refused(attempt(&c).await, text::SKILL_REQUIRED);
        train(&c, f.character, skill, 4).await;
        start_at(&mut c, &a, skill, filetime_now()).await;
        refused(attempt(&c).await, text::DUPLICATE);
        let other = *super::super::agents().values().find(|b| b.type_id == AGENT_TYPE_RESEARCH && b.id != a.id && !c.sde.missions.research.skills(b.id).is_empty()).unwrap();
        standing(&c, f.character, &other, [10.0; 3]).await;
        let other_skill = c.sde.missions.research.skills(other.id)[0]; train(&c, f.character, other_skill, 5).await;
        refused(business::start(&c.db, &c.sde, f.character, &other, other_skill, filetime_now, |v, _: crate::db::outbox::Outbox| async move { Ok(v) }).await, text::SLOTS_FULL);
        let mut r = Rig::new(c, peer, a, "research_refusals_are_atomic").await;
        let before = facts(&test_db, f.character, &a).await; r.state("refusal_before", before.clone());
        assert!(r.action("rp_refused", Some(ACT_BUY_ONE)).await.is_err());
        assert_eq!(facts(&test_db, f.character, &a).await, before);
        r.state("refusal_after", facts(&test_db, f.character, &a).await);
        r.close().await;
        let (mut c, peer, _, _) = setup(&test_db, f, 4).await;
        // An RP-affordable count whose canonical ISK fee exceeds the initial
        // funded balance must roll back its RP settlement and all side effects.
        let wallet = before["wallet_cents"].as_i64().unwrap();
        let count = wallet / 1_000_000 + 1;
        let now = filetime_now() + FILETIME_DAY * (count + 1);
        let snapshot = facts(&test_db, f.character, &a).await;
        let (db,sde)=(c.db.clone(),c.sde.clone());
        assert!(matches!(business::buy(&db,&sde,f.character,&a,count,move || now, |v,outbox:crate::db::outbox::Outbox|
            std::future::ready(crate::db::outbox::dispatch_client(v,outbox,&mut c))).await, Err(CallError::User { .. })));
        assert_eq!(facts(&test_db,f.character,&a).await,snapshot);
        assert!(c.outbox.is_empty());
        r.reconnect(c,peer).await; r.finish().await;
    }).await;
    cleanup(&db, f).await; assert!(result.is_ok(), "research refusal flow failed: {result:?}");
}
