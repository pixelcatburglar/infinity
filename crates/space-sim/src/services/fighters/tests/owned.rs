//! Real owner cancellation and native transaction-outcome recovery.
use super::*;
use crate::services::fighters::tests::fixture::{self, Carrier};
use crate::services::inventory::npc_loot::tests::support::{control_client, drive_gated};
use infinity_storage::dao::transaction_attempt::{self, AttemptStatus};
use std::{future::Future, pin::Pin, time::Duration};
#[derive(Clone)]
pub(in crate::services::fighters) struct PublicationGate { before: std::sync::Arc<(std::sync::Mutex<(bool, bool)>, std::sync::Condvar)>, after: std::sync::Arc<(std::sync::Mutex<(bool, bool)>, std::sync::Condvar)> }
impl PublicationGate {
    fn pair() -> std::sync::Arc<(std::sync::Mutex<(bool, bool)>, std::sync::Condvar)> { std::sync::Arc::new((std::sync::Mutex::new((false, false)), std::sync::Condvar::new())) }
    pub(in crate::services::fighters) fn new() -> Self { Self { before: Self::pair(), after: Self::pair() } }
    fn enter(point: &std::sync::Arc<(std::sync::Mutex<(bool, bool)>, std::sync::Condvar)>, label: &'static str) { let (lock, wait) = &**point; { let mut guard = lock.lock().unwrap(); guard.0 = true; wait.notify_all(); } let guard = lock.lock().unwrap(); let (guard, timeout) = wait.wait_timeout_while(guard, Duration::from_secs(30), |(_, released)| !*released).unwrap(); assert!(!timeout.timed_out() && guard.1, "{label}"); }
    pub(in crate::services::fighters) fn before(&self) { Self::enter(&self.before, "publication pre pause timed out"); }
    pub(in crate::services::fighters) fn after(&self) { Self::enter(&self.after, "publication post pause timed out"); }
    fn wait_entered(point: &std::sync::Arc<(std::sync::Mutex<(bool, bool)>, std::sync::Condvar)>, label: &'static str) { let (lock, wait) = &**point; let guard = lock.lock().unwrap(); let (guard, timeout) = wait.wait_timeout_while(guard, Duration::from_secs(30), |(entered, _)| !*entered).unwrap(); assert!(!timeout.timed_out() && guard.0, "{label}"); }
    pub(in crate::services::fighters) fn wait_before(&self) { Self::wait_entered(&self.before, "publication pre entry timed out"); }
    pub(in crate::services::fighters) fn wait_after(&self) { Self::wait_entered(&self.after, "publication post entry timed out"); }
    fn release(point: &std::sync::Arc<(std::sync::Mutex<(bool, bool)>, std::sync::Condvar)>) { let (lock, wait) = &**point; lock.lock().unwrap().1 = true; wait.notify_all(); }
    pub(in crate::services::fighters) fn release_before(&self) { Self::release(&self.before); }
    pub(in crate::services::fighters) fn release_after(&self) { Self::release(&self.after); }
}
pub(in crate::services::fighters) struct PublicationGateGuard(PublicationGate);
impl Drop for PublicationGateGuard { fn drop(&mut self) { self.0.release_before(); self.0.release_after(); } }

async fn assert_condition_gate_held(world: &World, system: i64) {
    let gate = world.lock_condition_snapshot(system);
    tokio::pin!(gate);
    std::future::poll_fn(|cx| {
        assert!(gate.as_mut().poll(cx).is_pending(), "actual solar-system gate is not held");
        std::task::Poll::Ready(())
    }).await;
}

#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL pointing to a dedicated database"]
async fn docked_waiter_cancellation_keeps_owned_split_until_drain() {
    if fixture::run_isolated(concat!(module_path!(), "::docked_waiter_cancellation_keeps_owned_split_until_drain")) { return; }
    let carrier = Carrier::create().await;
    let station = carrier.sde.map.stations().find(|station| {
        station.solar_system_id.is_some() && station.owner_id.is_some_and(|id| carrier.sde.npc_corporations.get(id).is_some())
    }).expect("NPC station with solar system");
    let station_id = station.station_id;
    let system = station.solar_system_id.unwrap();
    let corporation = station.owner_id.unwrap();
    carrier.db.execute("UPDATE game.characters SET station_id=$2,solar_system_id=$3,corporation_id=$4 WHERE character_id=$1", &[&carrier.owner, &station_id, &system, &corporation]).await.unwrap();
    carrier.db.execute("UPDATE game.items SET location_id=$2 WHERE item_id=$1", &[&carrier.ship, &station_id]).await.unwrap();
    let mut identity = carrier.identity();
    identity.station_id = Some(station_id);
    identity.system_id = None;
    identity.corp_id = corporation;
    let settings = infinity_config::scheduler::SchedulerConfig { retry_base_secs: 1, ..Default::default() };
    let world = carrier.world(&settings);
    let (sender, mut notices) = tokio::sync::mpsc::unbounded_channel();
    assert!(world.with(system, |_| ()).await.is_none());
    world.register_pilot(carrier.owner, sender);
    let control = control_client().await;
    let gate = 0x4f120001_i32 ^ carrier.owner as i32;
    let tag = format!("fighter_wait_{}", carrier.owner);
    let mut held = false;
    let outcome = crate::tests::catch_scenario(async {
        control.gate_fn(&tag, gate).await;
        control.client.execute(&format!("CREATE TRIGGER {tag} AFTER INSERT ON game.items FOR EACH ROW WHEN (NEW.owner_id={} AND NEW.location_id={} AND NEW.flag_id=159) EXECUTE FUNCTION game.{tag}()", carrier.owner, carrier.ship), &[]).await.unwrap();
        control.hold(gate).await;
        held = true;
        let mut load: Pin<Box<dyn Future<Output = _> + '_>> = Box::pin(super::super::load(&identity, &carrier.db, &world, &carrier.sde, carrier.source(), 159, carrier.policy()));
        let (ready, _) = drive_gated(&carrier.db, &control, &mut load, "%insert%").await;
        assert!(ready.is_none(), "load finished before the gated mutation");
        drop(load);
        world.fighters_close_public();
        let mut drain = Box::pin(world.fighters_drain());
        assert!(tokio::time::timeout(Duration::from_millis(50), drain.as_mut()).await.is_err());
        assert!(super::super::load(&identity, &carrier.db, &world, &carrier.sde, carrier.source(), 159, carrier.policy()).await.is_err());
        assert!(notices.try_recv().is_err());
        control.release().await;
        held = false;
        assert!(world.with(system, |_| ()).await.is_none());
        tokio::time::timeout(Duration::from_secs(30), drain).await.expect("owner did not drain");
        let tube = infinity_storage::dao::fighters::tubes::list(&carrier.db, carrier.ship).await.unwrap().pop().unwrap();
        let split = tube.squadron_id.unwrap();
        carrier.record(split);
        assert_ne!(split, carrier.source());
        let source = infinity_service::items::load_items(&carrier.db, &carrier.sde, infinity_storage::dao::items::loading::ItemQuery::Id(carrier.source())).await.unwrap().pop().unwrap();
        assert_eq!(source.quantity, 1);
        let record = infinity_storage::dao::fighters::read(&carrier.db, split).await.unwrap().unwrap();
        let members = infinity_storage::dao::fighters::members::list(&carrier.db, split, record.roster_generation).await.unwrap();
        let split_item = infinity_service::items::load_items(&carrier.db, &carrier.sde, infinity_storage::dao::items::loading::ItemQuery::Id(split)).await.unwrap().pop().unwrap();
        assert_eq!((split_item.location_id, split_item.flag_id, split_item.quantity), (carrier.ship, 159, members.len() as i64));
        assert_eq!(members.len(), crate::services::fit::fighters::squadron_size(&carrier.sde, carrier.fighter_type).unwrap());
        assert!(carrier.db.query_opt("SELECT job_id FROM game.jobs WHERE job_id=$1", &[&super::super::lifecycle::job_id(carrier.ship, 159)]).await.unwrap().is_some());
        fixture::assert_item_notices(&mut notices, &[carrier.source(), split]);
        assert!(notices.try_recv().is_err());
    }).await;
    fixture::cleanup_gate(control, held, &world, &carrier, &tag, &["game.items"]).await;
    if let Err(panic) = outcome { std::panic::resume_unwind(panic); }
}

#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL pointing to a dedicated database"]
async fn native_unknown_resolves_original_committed_and_aborted_attempts() {
    if fixture::run_isolated(concat!(module_path!(), "::native_unknown_resolves_original_committed_and_aborted_attempts")) { return; }
    for commit in [true, false] {
        let carrier = Carrier::create().await;
        let settings = infinity_config::scheduler::SchedulerConfig { retry_base_secs: 1, ..Default::default() };
        let world = carrier.world(&settings);
        let (sender, mut notices) = tokio::sync::mpsc::unbounded_channel();
        world.register_pilot(carrier.owner, sender);
        let control = control_client().await;
        let gate = 0x4f130001_i32 ^ carrier.owner as i32;
        let tag = format!("fighter_native_{}", carrier.owner);
        let mut held = false;
        let outcome = crate::tests::catch_scenario(async {
            control.gate_fn(&tag, gate).await;
            let sql = if commit {
                format!("CREATE CONSTRAINT TRIGGER {tag} AFTER INSERT OR UPDATE ON game.fighter_tubes DEFERRABLE INITIALLY DEFERRED FOR EACH ROW WHEN (NEW.controller_ship_id={}) EXECUTE FUNCTION game.{tag}()", carrier.ship)
            } else {
                format!("CREATE TRIGGER {tag} AFTER INSERT ON game.items FOR EACH ROW WHEN (NEW.owner_id={} AND NEW.location_id={} AND NEW.flag_id=159) EXECUTE FUNCTION game.{tag}()", carrier.owner, carrier.ship)
            };
            control.client.execute(&sql, &[]).await.unwrap();
            control.hold(gate).await;
            held = true;
            let owner = world.fighters();
            let waiter = owner.submit(world.clone(), carrier.ship, Request::Load { identity: carrier.identity(), fighter: carrier.source(), flag: 159, policy: carrier.policy() }).unwrap();
            let mut response: Pin<Box<dyn Future<Output = _> + '_>> = Box::pin(waiter);
            let (ready, _) = drive_gated(&carrier.db, &control, &mut response, if commit { "%commit%" } else { "%insert%" }).await;
            assert!(ready.is_none(), "transaction finished before the gate");
            let live = {
                let mut state = infinity_core::poison::lock_or_exit(owner.state.lock());
                let live = state.lanes.get(&carrier.ship).unwrap().live.clone();
                state.children.abort_all();
                live
            };
            let xid = infinity_core::poison::lock_or_exit(live.xid.lock()).clone().expect("the real transaction captured an xid");
            if commit { assert!(infinity_core::poison::lock_or_exit(live.seal.lock()).is_some()); }
            tokio::time::timeout(Duration::from_secs(30), async {
                while infinity_core::poison::lock_or_exit(live.result.lock()).is_none() { tokio::task::yield_now().await; }
            }).await.expect("the aborted child was not reaped");
            assert_eq!(transaction_attempt::status_in(&carrier.db, &xid).await.unwrap(), AttemptStatus::Unknown);
            assert!(notices.try_recv().is_err());
            let mut drain = Box::pin(world.fighters_drain());
            assert!(tokio::time::timeout(Duration::from_millis(50), drain.as_mut()).await.is_err());
            control.release().await;
            held = false;
            let expected = if commit { AttemptStatus::Committed } else { AttemptStatus::Aborted };
            tokio::time::timeout(Duration::from_secs(30), async {
                loop {
                    if transaction_attempt::status_in(&carrier.db, &xid).await.unwrap() == expected { break; }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            }).await.expect("native outcome did not resolve");
            tokio::time::timeout(Duration::from_secs(30), drain).await.expect("owner did not drain");
            let result = response.await;
            if commit {
                let Ok(Ok(Answer::Inventory(Some(bound)))) = result else { panic!("committed attempt lost its sealed answer") };
                carrier.record(bound.squadron);
                assert_ne!(bound.squadron, carrier.source());
                let tube = infinity_storage::dao::fighters::tubes::list(&carrier.db, carrier.ship).await.unwrap().pop().unwrap();
                assert_eq!(tube.squadron_id, Some(bound.squadron));
                assert!(carrier.db.query_opt("SELECT job_id FROM game.jobs WHERE job_id=$1", &[&super::super::lifecycle::job_id(carrier.ship, 159)]).await.unwrap().is_some());
                let record = infinity_storage::dao::fighters::read(&carrier.db, bound.squadron).await.unwrap().unwrap();
                let members = infinity_storage::dao::fighters::members::list(&carrier.db, bound.squadron, record.roster_generation).await.unwrap();
                assert_eq!(members.len(), bound.quantity as usize);
                fixture::assert_item_notices(&mut notices, &[carrier.source(), bound.squadron]);
                assert_eq!(transaction_attempt::status_in(&carrier.db, &xid).await.unwrap(), AttemptStatus::Committed);
                owner.committed(carrier.ship, &live);
                assert!(infinity_core::poison::lock_or_exit(owner.state.lock()).unknown.is_empty());
                assert_eq!(infinity_storage::dao::fighters::members::list(&carrier.db, bound.squadron, record.roster_generation).await.unwrap(), members);
                let source = infinity_service::items::load_items(&carrier.db, &carrier.sde, infinity_storage::dao::items::loading::ItemQuery::Id(carrier.source())).await.unwrap().pop().unwrap();
                assert_eq!(source.quantity, 1);
                let count: i64 = carrier.db.query_one("SELECT count(*) AS count FROM game.items WHERE owner_id=$1 AND location_id=$2 AND flag_id=159", &[&carrier.owner, &carrier.ship]).await.unwrap().get("count");
                assert_eq!(count, 1);
            } else {
                assert!(matches!(result, Ok(Err(_))));
                assert!(infinity_storage::dao::fighters::tubes::list(&carrier.db, carrier.ship).await.unwrap().is_empty());
                let count: i64 = carrier.db.query_one("SELECT count(*) AS count FROM game.items WHERE owner_id=$1 AND location_id=$2 AND flag_id=159", &[&carrier.owner, &carrier.ship]).await.unwrap().get("count");
                assert_eq!(count, 0);
                assert!(infinity_storage::dao::fighters::read(&carrier.db, carrier.source()).await.unwrap().is_none());
                assert!(carrier.db.query_opt("SELECT job_id FROM game.jobs WHERE job_id=$1", &[&super::super::lifecycle::job_id(carrier.ship, 159)]).await.unwrap().is_none());
                let source = infinity_service::items::load_items(&carrier.db, &carrier.sde, infinity_storage::dao::items::loading::ItemQuery::Id(carrier.source())).await.unwrap().pop().unwrap();
                assert_eq!(source.quantity, i64::try_from(crate::services::fit::fighters::squadron_size(&carrier.sde, carrier.fighter_type).unwrap()).unwrap() + 1);
            }
            assert!(notices.try_recv().is_err());
            assert!(infinity_core::poison::lock_or_exit(owner.state.lock()).lanes.is_empty());
        }).await;
        fixture::cleanup_gate(control, held, &world, &carrier, &tag, &["game.items", "game.fighter_tubes"]).await;
        if let Err(panic) = outcome { std::panic::resume_unwind(panic); }
    }
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires INFINITY_TEST_DATABASE_URL pointing to a dedicated database"]
async fn committed_publication_finishes_from_its_original_receipt() {
    if fixture::run_isolated(concat!(module_path!(), "::committed_publication_finishes_from_its_original_receipt")) { return; }
    let carrier = Carrier::create().await;
    let settings = infinity_config::scheduler::SchedulerConfig { retry_base_secs: 1, ..Default::default() };
    let world = carrier.world(&settings);
    let control = control_client().await;
    let sql_gate = 0x4f140001_i32 ^ carrier.owner as i32;
    let tag = format!("fighter_publish_{}", carrier.owner);
    let mut held = false;
    let (sender, mut notices) = tokio::sync::mpsc::unbounded_channel();
    let pilot = fixture::bind_launch_pilot(&world, &carrier, sender).await;
    let gate = PublicationGate::new();
    let _guard = PublicationGateGuard(gate.clone());
    let outcome = crate::tests::catch_scenario(async {
        let flag = 159i64;
        let bound = super::super::load(&carrier.identity(), &carrier.db, &world, &carrier.sde, carrier.source(), flag, carrier.policy()).await.unwrap();
        carrier.record(bound.squadron);
        let owner = world.fighters();
        let loading: super::super::lifecycle::OwnedTask = serde_json::from_str(&carrier.db.query_one("SELECT payload FROM game.jobs WHERE job_id=$1", &[&super::super::lifecycle::job_id(carrier.ship, flag as i32)]).await.unwrap().get::<_, String>("payload")).unwrap();
        while infinity_core::time::filetime_now() < loading.deadline { tokio::time::sleep(Duration::from_millis(10)).await; }
        super::super::lifecycle::handle(carrier.db.clone(), world.clone(), infinity_storage::jobs::Job { id: super::super::lifecycle::job_id(carrier.ship, flag as i32), kind: super::super::lifecycle::KIND.into(), due_at: loading.deadline, payload: serde_json::to_string(&loading).unwrap() }).await.unwrap();
        super::super::launch(&carrier.identity(), &carrier.db, &world, &carrier.sde, &[flag]).await.unwrap();
        let launched: super::super::lifecycle::OwnedTask = serde_json::from_str(&carrier.db.query_one("SELECT payload FROM game.jobs WHERE job_id=$1", &[&super::super::lifecycle::job_id(carrier.ship, flag as i32)]).await.unwrap().get::<_, String>("payload")).unwrap();
        while infinity_core::time::filetime_now() < launched.deadline { tokio::time::sleep(Duration::from_millis(10)).await; }
        while notices.try_recv().is_ok() {}
        control.gate_fn(&tag, sql_gate).await;
        control.client.execute(&format!("CREATE CONSTRAINT TRIGGER {tag} AFTER UPDATE ON game.fighter_tubes DEFERRABLE INITIALLY DEFERRED FOR EACH ROW WHEN (NEW.controller_ship_id={}) EXECUTE FUNCTION game.{tag}()", carrier.ship), &[]).await.unwrap();
        control.hold(sql_gate).await;
        held = true;
        let completion = owner.submit(world.clone(), carrier.ship, Request::Complete { task: launched, internal: true }).unwrap();
        let live = { let state = infinity_core::poison::lock_or_exit(owner.state.lock()); state.lanes.get(&carrier.ship).unwrap().live.clone() };
        *infinity_core::poison::lock_or_exit(live.publication_gate.lock()) = Some(gate.clone());
        let mut response: Pin<Box<dyn Future<Output = _> + '_>> = Box::pin(completion);
        let (ready, _) = drive_gated(&carrier.db, &control, &mut response, "%commit%").await;
        assert!(ready.is_none());
        control.release().await;
        held = false;
        gate.wait_before();
        assert_condition_gate_held(&world, carrier.system).await;
        assert!(infinity_core::poison::lock_or_exit(live.seal.lock()).as_ref().is_some_and(|seal| seal.committed));
        drop(response);
        let publication = { let state = infinity_core::poison::lock_or_exit(owner.state.lock()); state.tasks.values().filter(|(_, _, kind)| matches!(kind, ChildKind::Publication { .. })).count() == 1 && state.children.len() == 1 };
        assert!(publication);
        infinity_core::poison::lock_or_exit(owner.state.lock()).children.abort_all();
        let mut drain = Box::pin(world.fighters_drain());
        assert!(tokio::time::timeout(Duration::from_millis(50), drain.as_mut()).await.is_err());
        assert_condition_gate_held(&world, carrier.system).await;
        gate.release_before();
        gate.wait_after();
        assert_condition_gate_held(&world, carrier.system).await;
        gate.release_after();
        tokio::time::timeout(Duration::from_secs(30), drain).await.unwrap();
        drop(tokio::time::timeout(Duration::from_secs(30), world.lock_condition_snapshot(carrier.system)).await.expect("condition gate release timed out").expect("condition gate unavailable after terminal"));
        assert_eq!(carrier.db.query_one("SELECT count(*) AS count FROM game.items WHERE item_id=$1", &[&bound.squadron]).await.unwrap().get::<_, i64>("count"), 1);
        fixture::assert_item_notices(&mut notices, &[bound.squadron]);
        let installed = world.with(carrier.system, { let id = bound.squadron; move |system| system.installed_squadron(id).map(|(squadron, key, _)| (key, squadron.members().len(), system.ball(id).is_some())) }).await.unwrap();
        assert_eq!(installed, Some((infinity_dogma::Key::Drone(bound.squadron), bound.quantity as usize, true)));
        drop(pilot);
    }).await;
    fixture::cleanup_gate(control, held, &world, &carrier, &tag, &["game.fighter_tubes"]).await;
    if let Err(panic) = outcome { std::panic::resume_unwind(panic); }
}

async fn wait_for_landing(carrier: &Carrier, flag: i64) -> super::super::lifecycle::OwnedTask {
    let job_id = super::super::lifecycle::job_id(carrier.ship, flag as i32);
    for _ in 0..200 {
        let payload = carrier.db.query_opt("SELECT payload FROM game.jobs WHERE job_id=$1", &[&job_id]).await.unwrap()
            .map(|row| row.get::<_, String>("payload"));
        if let Some(payload) = payload {
            if let Ok(task) = serde_json::from_str::<super::super::lifecycle::OwnedTask>(&payload) {
                if task.task == super::super::lifecycle::Task::Landing { return task; }
            }
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("the recalled fighter did not enter the authored Landing");
}

/// Recall key success and main refusal. An in-range in-space squadron is handed
/// by the existing tick to the real authored Landing and keeps its contact; a
/// tube that is no longer in space and a malformed request are refused.
#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL pointing to a dedicated database"]
async fn recall_lands_in_range_and_refuses_non_landing_tube() {
    if fixture::run_isolated(concat!(module_path!(), "::recall_lands_in_range_and_refuses_non_landing_tube")) { return; }
    let carrier = Carrier::create().await;
    let settings = infinity_config::scheduler::SchedulerConfig { retry_base_secs: 1, ..Default::default() };
    let world = carrier.world(&settings);
    let (sender, mut notices) = tokio::sync::mpsc::unbounded_channel();
    let pilot = fixture::bind_launch_pilot(&world, &carrier, sender).await;
    let flag = 159i64;
    let outcome = crate::tests::catch_scenario(async {
        let squadron = fixture::launch_in_space(&carrier, &world, flag).await;
        while notices.try_recv().is_ok() {}

        let results = super::super::recall(&carrier.identity(), &carrier.db, &world, &carrier.sde, &[(flag, squadron)]).await.unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!((results[0].tube, results[0].squadron), (flag, Some(squadron)));
        assert_eq!(results[0].outcome, super::super::RecallOutcome::Landing);
        let landing = wait_for_landing(&carrier, flag).await;
        let contact = landing.landing.as_ref().expect("landing keeps its contact").contact;
        let row = infinity_storage::dao::fighters::tubes::list(&carrier.db, carrier.ship).await.unwrap().into_iter().find(|row| row.tube_flag == flag as i32).unwrap();
        assert_eq!(row.phase.as_str(), crate::space::fighters::tubes::LANDING);
        let held = world.with(carrier.system, move |system| system.owns_contact(squadron, contact)).await.unwrap();
        assert!(held, "the committed Landing keeps its physical contact");

        let refused = super::super::recall(&carrier.identity(), &carrier.db, &world, &carrier.sde, &[(flag, squadron)]).await.unwrap();
        assert_eq!(refused[0].outcome, super::super::RecallOutcome::Refused);
        assert!(super::super::recall(&carrier.identity(), &carrier.db, &world, &carrier.sde, &[(flag, squadron), (4096, squadron)]).await.is_err());
        drop(pilot);
    }).await;
    world.fighters_drain().await;
    fixture::cleanup(&carrier).await;
    if let Err(panic) = outcome { std::panic::resume_unwind(panic); }
}

/// Recall from outside scoop range: one authenticated call registers the
/// navigation intent, the existing tick issues the real follow toward the
/// carrier, and contact then hands off to the authored Landing automatically.
#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL pointing to a dedicated database"]
async fn recall_out_of_range_follows_and_lands_automatically() {
    if fixture::run_isolated(concat!(module_path!(), "::recall_out_of_range_follows_and_lands_automatically")) { return; }
    let carrier = Carrier::create().await;
    let settings = infinity_config::scheduler::SchedulerConfig { retry_base_secs: 1, ..Default::default() };
    let world = carrier.world(&settings);
    let (sender, mut notices) = tokio::sync::mpsc::unbounded_channel();
    let pilot = fixture::bind_launch_pilot(&world, &carrier, sender).await;
    let flag = 159i64;
    let outcome = crate::tests::catch_scenario(async {
        let squadron = fixture::launch_in_space(&carrier, &world, flag).await;
        while notices.try_recv().is_ok() {}
        let parent = carrier.ship;
        let (carrier_pos, carrier_radius, craft_radius) = world.with(carrier.system, move |system| {
            let carrier_ball = system.sampled_ball(parent)?;
            let craft = system.sampled_ball(squadron)?;
            Some((carrier_ball.pos, carrier_ball.radius, craft.radius))
        }).await.unwrap().unwrap();
        let separation = infinity_core::consts::fighters::FIGHTER_SCOOP_RANGE + 200.0 + f64::from(carrier_radius) + f64::from(craft_radius);
        let far = [carrier_pos[0] + separation, carrier_pos[1], carrier_pos[2]];
        world.with(carrier.system, move |system| system.command(squadron, move |ball, _, _| { ball.pos = far; Vec::new() })).await.unwrap();
        tokio::time::sleep(Duration::from_millis(300)).await;
        let initial = world.with(carrier.system, move |system| {
            let carrier_ball = system.sampled_ball(parent)?;
            let craft = system.sampled_ball(squadron)?;
            Some(crate::space::dist(carrier_ball.pos, craft.pos) - f64::from(carrier_ball.radius) - f64::from(craft.radius))
        }).await.unwrap().unwrap();
        assert!(initial > infinity_core::consts::fighters::FIGHTER_SCOOP_RANGE, "out-of-range premise: {initial}");
        let results = super::super::recall(&carrier.identity(), &carrier.db, &world, &carrier.sde, &[(flag, squadron)]).await.unwrap();
        assert_eq!(results[0].outcome, super::super::RecallOutcome::Approaching);
        let mut followed = false;
        for _ in 0..50 {
            let mode = world.with(carrier.system, move |system| system.ball(squadron).map(|ball| ball.mode)).await.unwrap();
            if mode == Some(crate::space::MODE_FOLLOW) { followed = true; break; }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert!(followed, "the recall tick must issue the real follow");
        let landing = wait_for_landing(&carrier, flag).await;
        assert!(landing.landing.is_some());
        drop(pilot);
    }).await;
    world.fighters_drain().await;
    fixture::cleanup(&carrier).await;
    if let Err(panic) = outcome { std::panic::resume_unwind(panic); }
}

#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL and published fighter content"]
async fn lua_dispatched_load_uses_the_pinned_package_and_refuses_bad_kwargs() {
    if fixture::run_isolated(concat!(module_path!(), "::lua_dispatched_load_uses_the_pinned_package_and_refuses_bad_kwargs")) { return; }
    let carrier = Carrier::create().await;
    let identity = carrier.identity();
    let settings = infinity_config::scheduler::SchedulerConfig { retry_base_secs: 1, ..Default::default() };
    let world = carrier.world(&settings);
    let config = std::sync::Arc::new(infinity_config::Config::default());
    let login = crate::handshake::Login { user_id: carrier.account, user_name: "fighter".into(), role: 0, client_id: 1, session_id: 1, language_id: "EN".into() };
    let (_listener, _peer, mut client) = crate::services::tests::connected_client(carrier.db.clone(), carrier.sde.clone(), world.clone(), config, login).await;
    client.login.user_id = carrier.account;
    let (sender, _notices) = tokio::sync::mpsc::unbounded_channel();
    client.notify_tx = sender.clone();
    world.register_pilot(carrier.owner, sender.clone());
    let _pilot = fixture::bind_launch_pilot(&world, &carrier, sender).await;
    client.session.apply(vec![
        ("charid", marshal::Value::Int(identity.char_id)),
        ("shipid", marshal::Value::Int(identity.ship_id.unwrap_or(0))),
        ("solarsystemid", marshal::Value::Int(identity.system_id.unwrap_or(0))),
        ("solarsystemid2", marshal::Value::Int(identity.system_id.unwrap_or(0))),
        ("stationid", identity.station_id.map(marshal::Value::Int).unwrap_or(marshal::Value::None)),
    ]);
    let pinned = carrier.policy();
    let outcome = crate::tests::catch_scenario(async {
        let args = [marshal::Value::Int(carrier.source()), marshal::Value::Int(159)];
        let empty = marshal::Value::Dict(vec![]);
        let bad = marshal::Value::dict([("unexpected", marshal::Value::Bool(true))]);
        let bad_call = infinity_service::call::Call { request: None, service: "fighterMgr", method: "LoadFightersToTube", args: &args, kwargs: &bad, bound: false, bind_params: None };
        assert!(crate::lua::dispatch(&mut client, &bad_call).await.expect("fighter Load captured by Lua").is_err());
        let before = infinity_service::items::load_items(&carrier.db, &carrier.sde, infinity_storage::dao::items::loading::ItemQuery::Id(carrier.source())).await.unwrap().pop().unwrap().quantity;
        let job = super::super::lifecycle::job_id(carrier.ship, 159);
        assert_eq!(carrier.db.query_one("SELECT count(*) AS n FROM game.jobs WHERE job_id=$1", &[&job]).await.unwrap().get::<_, i64>("n"), 0);
        let call = infinity_service::call::Call { request: None, service: "fighterMgr", method: "LoadFightersToTube", args: &args, kwargs: &empty, bound: false, bind_params: None };
        let result = crate::lua::dispatch(&mut client, &call).await.expect("fighter Load captured by Lua").unwrap();
        assert_eq!(result, marshal::Value::None);
        let tube = infinity_storage::dao::fighters::tubes::list(&carrier.db, carrier.ship).await.unwrap().pop().unwrap();
        assert_eq!(tube.phase, crate::space::fighters::tubes::LOADING);
        assert!(tube.task.is_some() && tube.squadron_id.is_some());
        assert_eq!(tube.deadline.unwrap() - tube.started_at.unwrap(), infinity_core::time::filetime_ticks_from_seconds(1));
        let task: super::super::lifecycle::OwnedTask = serde_json::from_str(&carrier.db.query_one("SELECT payload FROM game.jobs WHERE job_id=$1", &[&job]).await.unwrap().get::<_, String>("payload")).unwrap();
        assert_eq!((task.content_namespace.as_str(), task.content_version.as_str()), (pinned.namespace(), pinned.version()));
        let left = infinity_service::items::load_items(&carrier.db, &carrier.sde, infinity_storage::dao::items::loading::ItemQuery::Id(carrier.source())).await.unwrap().pop().unwrap().quantity;
        assert!(left < before);
        let loaded = infinity_storage::dao::fighters::members::list(&carrier.db, tube.squadron_id.unwrap(), task.roster_generation).await.unwrap().len() as i64;
        assert_eq!(loaded + left, before);
    }).await;
    world.fighters_close_public();
    world.fighters_drain().await;
    fixture::cleanup(&carrier).await;
    if let Err(panic) = outcome { std::panic::resume_unwind(panic); }
}

#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL and published fighter content"]
async fn lua_carrier_loop_lands_refuels_and_conserves_quantity() {
    use marshal::Value;
    use crate::services::fighters::lifecycle::Task;
    if fixture::run_isolated(concat!(module_path!(), "::lua_carrier_loop_lands_refuels_and_conserves_quantity")) { return; }
    let carrier = Carrier::create().await;
    let identity = carrier.identity();
    let settings = infinity_config::scheduler::SchedulerConfig { retry_base_secs: 1, ..Default::default() };
    let world = carrier.world(&settings);
    let login = crate::handshake::Login { user_id: carrier.account, user_name: "fighter".into(), role: 0, client_id: 1, session_id: 1, language_id: "EN".into() };
    let (_listener, _peer, mut client) = crate::services::tests::connected_client(carrier.db.clone(), carrier.sde.clone(), world.clone(), std::sync::Arc::new(infinity_config::Config::default()), login).await;
    let (sender, mut notices) = tokio::sync::mpsc::unbounded_channel();
    client.notify_tx = sender.clone();
    let _pilot = fixture::bind_launch_pilot(&world, &carrier, sender).await;
    client.session.apply(vec![
        ("charid", Value::Int(identity.char_id)), ("shipid", Value::Int(identity.ship_id.unwrap())),
        ("solarsystemid", Value::Int(identity.system_id.unwrap())), ("solarsystemid2", Value::Int(identity.system_id.unwrap())), ("stationid", Value::None),
    ]);
    let pin = carrier.policy();
    let outcome = crate::tests::catch_scenario(async {
        let flag = 159i64;
        let source = carrier.source();
        let before = infinity_service::items::load_items(&carrier.db, &carrier.sde, infinity_storage::dao::items::loading::ItemQuery::Id(source)).await.unwrap().pop().unwrap().quantity;
        let empty = Value::Dict(vec![]);
        let bad = Value::dict([("unexpected", Value::Bool(true))]);
        let args = [Value::Int(source), Value::Int(flag)];
        let call = infinity_service::call::Call { request: None, service: "fighterMgr", method: "LoadFightersToTube", args: &args, kwargs: &bad, bound: false, bind_params: None };
        assert!(crate::lua::dispatch(&mut client, &call).await.unwrap().is_err());
        carrier.assert_untouched(carrier.owner).await;
        let call = infinity_service::call::Call { kwargs: &empty, ..call };
        assert_eq!(crate::lua::dispatch(&mut client, &call).await.unwrap().unwrap(), Value::None);
        let tube = infinity_storage::dao::fighters::tubes::list(&carrier.db, carrier.ship).await.unwrap().pop().unwrap();
        let squadron = tube.squadron_id.unwrap();
        carrier.record(squadron);
        assert_eq!(tube.phase, crate::space::fighters::tubes::LOADING);
        assert_eq!(tube.deadline.unwrap() - tube.started_at.unwrap(), infinity_core::time::filetime_ticks_from_seconds(1));
        let left = infinity_service::items::load_items(&carrier.db, &carrier.sde, infinity_storage::dao::items::loading::ItemQuery::Id(source)).await.unwrap().pop().unwrap().quantity;
        let count = before - left;
        assert!(count > 0 && left > 0);
        let snapshot = infinity_service::call::Call { request: None, service: "fighterMgr", method: "GetFightersForShip", args: &[], kwargs: &empty, bound: false, bind_params: None };
        assert_eq!(crate::lua::dispatch(&mut client, &snapshot).await.unwrap().unwrap(), Value::Tuple(vec![Value::List(vec![crate::services::fighters::wire::row(flag, squadron, carrier.fighter_type, count)]), Value::List(vec![]), Value::Dict(vec![])]));
        let expected = vec![Value::Int(flag), Value::str(tube.phase.as_str()), Value::Int(tube.started_at.unwrap()), Value::Int(tube.deadline.unwrap()), Value::None];
        assert!(std::iter::from_fn(|| notices.try_recv().ok()).any(|(name, args)| name == "OnFighterTubeTaskStatus" && args == expected));
        let loading = fixture::finish_task(&carrier, &world, flag).await;
        assert_eq!(loading.task, Task::Load);
        assert_eq!((loading.content_namespace.as_str(), loading.content_version.as_str()), (pin.namespace(), pin.version()));
        assert_eq!(infinity_storage::dao::fighters::members::list(&carrier.db, squadron, loading.roster_generation).await.unwrap().len() as i64, count);
        assert_eq!(infinity_storage::dao::fighters::tubes::list(&carrier.db, carrier.ship).await.unwrap().pop().unwrap().phase, crate::space::fighters::tubes::READY);
        let args = [Value::List(vec![Value::Int(flag)])];
        let call = infinity_service::call::Call { request: None, service: "fighterMgr", method: "LaunchFightersFromTubes", args: &args, kwargs: &empty, bound: false, bind_params: None };
        assert_eq!(crate::lua::dispatch(&mut client, &call).await.unwrap().unwrap(), Value::Dict(vec![(Value::Int(flag), Value::None)]));
        assert_eq!(fixture::finish_task(&carrier, &world, flag).await.task, Task::Launch);
        let state = crate::lua::dispatch(&mut client, &snapshot).await.unwrap().unwrap();
        match state {
            Value::Tuple(parts) => {
                assert_eq!(parts[0], Value::List(vec![]));
                assert_eq!(parts[1], Value::List(vec![crate::services::fighters::wire::row(flag, squadron, carrier.fighter_type, count)]));
                match &parts[2] {
                    Value::Dict(states) => assert!(matches!(states.as_slice(), [(Value::Int(id), Value::Tuple(slots))] if *id == squadron && matches!(&slots[..], [Value::Dict(charges), Value::Dict(_)] if !charges.is_empty()))),
                    _ => panic!("missing ability states"),
                }
            }
            _ => panic!("invalid fighter snapshot"),
        }
        assert!(world.with(carrier.system, move |system| system.installed_squadron(squadron).is_some()).await.unwrap());
        let anchor = world.with(carrier.system, move |system| system.ball(carrier.ship).map(|ball| ball.pos)).await.unwrap().expect("carrier ball position");
        for (command, extra, expected_mode) in [
            ("GOTO_POINT", vec![Value::List(vec![Value::Float(anchor[0] + 100.0), Value::Float(anchor[1]), Value::Float(anchor[2])])], crate::space::MODE_GOTO),
            ("FOLLOW", vec![Value::Int(carrier.ship), Value::Float(100.0)], crate::space::MODE_FOLLOW),
            ("ORBIT", vec![Value::Int(carrier.ship), Value::Float(100.0)], crate::space::MODE_ORBIT),
            ("STOP", vec![], crate::space::MODE_STOP),
        ] {
            let mut args = vec![Value::List(vec![Value::Int(squadron)]), Value::str(command)];
            args.extend(extra);
            let call = infinity_service::call::Call { request: None, service: "fighterMgr", method: "ExecuteMovementCommandOnFighters", args: &args, kwargs: &empty, bound: false, bind_params: None };
            let result = crate::lua::dispatch(&mut client, &call).await.unwrap();
            if let Err(error) = &result {
                panic!("fighter movement command {command} args {args:?} refused with {error:?}");
            }
            assert_eq!(result.unwrap(), Value::None);
            tokio::time::timeout(Duration::from_secs(10), async {
                loop {
                    if world.with(carrier.system, move |system| system.ball(squadron).is_some_and(|ball| ball.mode == expected_mode)).await.unwrap() { break; }
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            }).await.expect("fighter movement did not reach the actor");
        }
        let args = [Value::List(vec![Value::Int(squadron), Value::Int(source)]), Value::str("GOTO_POINT"), Value::Tuple(vec![Value::Float(200.0), Value::Float(0.0), Value::Float(0.0)])];
        let call = infinity_service::call::Call { request: None, service: "fighterMgr", method: "ExecuteMovementCommandOnFighters", args: &args, kwargs: &empty, bound: false, bind_params: None };
        assert!(crate::lua::dispatch(&mut client, &call).await.unwrap().is_err());
        assert!(world.with(carrier.system, move |system| system.ball(squadron).is_some_and(|ball| ball.mode == crate::space::MODE_STOP)).await.unwrap());
        let initial = infinity_storage::dao::fighters::abilities::member_states_read(&carrier.db, squadron, loading.roster_generation).await.unwrap();
        assert!(!initial.is_empty());
        let tube_before = infinity_storage::dao::fighters::tubes::list(&carrier.db, carrier.ship).await.unwrap();
        let job_id = super::super::lifecycle::job_id(carrier.ship, flag as i32);
        let args = [Value::List(vec![Value::Int(source)])];
        let call = infinity_service::call::Call { request: None, service: "fighterMgr", method: "RecallFightersToTubes", args: &args, kwargs: &empty, bound: false, bind_params: None };
        match crate::lua::dispatch(&mut client, &call).await.unwrap().unwrap() {
            Value::Dict(results) => {
                assert_eq!(results.len(), 1);
                assert_eq!(results[0].0, Value::Int(source));
                assert_ne!(results[0].1, Value::None);
            }
            _ => panic!("invalid recall result"),
        }
        assert_eq!(infinity_storage::dao::fighters::tubes::list(&carrier.db, carrier.ship).await.unwrap(), tube_before);
        assert!(carrier.db.query_opt("SELECT job_id FROM game.jobs WHERE job_id=$1", &[&job_id]).await.unwrap().is_none());
        assert_eq!(infinity_service::items::load_items(&carrier.db, &carrier.sde, infinity_storage::dao::items::loading::ItemQuery::Id(source)).await.unwrap().pop().unwrap().quantity, left);
        let args = [Value::List(vec![Value::Int(squadron)])];
        let call = infinity_service::call::Call { request: None, service: "fighterMgr", method: "RecallFightersToTubes", args: &args, kwargs: &empty, bound: false, bind_params: None };
        assert_eq!(crate::lua::dispatch(&mut client, &call).await.unwrap().unwrap(), Value::Dict(vec![(Value::Int(squadron), Value::None)]));
        let landing = wait_for_landing(&carrier, flag).await;
        let contact = landing.landing.as_ref().unwrap().contact;
        let args = [Value::List(vec![Value::Int(squadron)]), Value::str("STOP")];
        let call = infinity_service::call::Call { request: None, service: "fighterMgr", method: "ExecuteMovementCommandOnFighters", args: &args, kwargs: &empty, bound: false, bind_params: None };
        assert!(crate::lua::dispatch(&mut client, &call).await.unwrap().is_err());
        assert!(world.with(carrier.system, move |system| system.owns_contact(squadron, contact)).await.unwrap());
        assert_eq!(fixture::finish_task(&carrier, &world, flag).await, landing);
        assert_eq!(fixture::finish_task(&carrier, &world, flag).await.task, Task::Refuelling);
        assert_eq!(infinity_storage::dao::fighters::tubes::list(&carrier.db, carrier.ship).await.unwrap().pop().unwrap().phase, crate::space::fighters::tubes::READY);
        assert_eq!(infinity_storage::dao::fighters::members::list(&carrier.db, squadron, loading.roster_generation).await.unwrap().len() as i64, count);
        assert_eq!(infinity_storage::dao::fighters::abilities::member_states_read(&carrier.db, squadron, loading.roster_generation).await.unwrap(), initial);
        let args = [Value::Int(flag)];
        let call = infinity_service::call::Call { request: None, service: "fighterMgr", method: "UnloadTubeToFighterBay", args: &args, kwargs: &empty, bound: false, bind_params: None };
        assert_eq!(crate::lua::dispatch(&mut client, &call).await.unwrap().unwrap(), Value::None);
        assert_eq!(fixture::finish_task(&carrier, &world, flag).await.task, Task::Unload);
        let tube = infinity_storage::dao::fighters::tubes::list(&carrier.db, carrier.ship).await.unwrap().pop().unwrap();
        assert_eq!(tube.phase, crate::space::fighters::tubes::EMPTY);
        assert!(tube.squadron_id.is_none());
        assert!(!world.with(carrier.system, move |system| system.installed_squadron(squadron).is_some()).await.unwrap());
        let rows = carrier.db.query_one("SELECT COALESCE(sum(quantity),0)::bigint AS quantity FROM game.items WHERE owner_id=$1 AND location_id=$2 AND flag_id=$3 AND type_id=$4", &[&carrier.owner, &carrier.ship, &infinity_core::consts::FLAG_FIGHTER_BAY, &carrier.fighter_type]).await.unwrap();
        assert_eq!(rows.get::<_, i64>("quantity"), before);
    }).await;
    world.fighters_close_public();
    world.fighters_drain().await;
    fixture::cleanup(&carrier).await;
    if let Err(panic) = outcome { std::panic::resume_unwind(panic); }
}

#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL and published fighter content"]
async fn lua_rearm_quote_uses_actual_skill_and_rejects_forged_hull() {
    use marshal::Value;
    if fixture::run_isolated(concat!(module_path!(), "::lua_rearm_quote_uses_actual_skill_and_rejects_forged_hull")) { return; }
    let mut carrier = Carrier::create().await;
    let settings = infinity_config::scheduler::SchedulerConfig { retry_base_secs: 1, ..Default::default() };
    let world = carrier.world(&settings);
    let login = crate::handshake::Login { user_id: carrier.account, user_name: "fighter".into(), role: 0, client_id: 1, session_id: 1, language_id: "EN".into() };
    let (_listener, _peer, mut client) = crate::services::tests::connected_client(carrier.db.clone(), carrier.sde.clone(), world.clone(), std::sync::Arc::new(infinity_config::Config::default()), login).await;
    let identity = carrier.identity();
    client.session.apply(vec![("charid", Value::Int(identity.char_id)), ("shipid", Value::Int(carrier.ship)), ("solarsystemid", Value::Int(carrier.system)), ("solarsystemid2", Value::Int(carrier.system)), ("stationid", Value::None)]);
    let outcome = crate::tests::catch_scenario(async {
        let pin = carrier.policy();
        let definitions = pin.fighters().unwrap();
        let bonus_attr = carrier.sde.dogma.attributes_by_name("fighterAbilityRearmTimePerChargeShipBonus").next().unwrap().attribute_id;
        let rearm_attr = carrier.sde.dogma.attributes_by_name("fighterAbilityRearmTimePerCharge").next().unwrap().attribute_id;
        let effect = carrier.sde.dogma.effects_by_name("fighterRearmTimePerChargeReduce").next().unwrap();
        let (ship_type, fighter_type) = carrier.sde.types.iter().filter(|ship| ship.category_id == Some(infinity_core::consts::CATEGORY_SHIP)
            && ship.published == Some(true) && ship.attribute(bonus_attr).is_some_and(|value| value.is_finite() && value != 0.0)
            && ship.effects().iter().any(|entry| entry.effect_id == effect.effect_id))
            .find_map(|ship| definitions.carrier.iter().find(|fighter| {
                fighter.slots.iter().any(|slot| slot.slot == 2 && slot.charges.is_some_and(|charges| charges > 0) && slot.rearm_seconds.is_some_and(|base| base > 0.0))
                    && crate::services::fit::fighters::class_of(&carrier.sde, fighter.type_id).is_some()
                    && crate::services::fit::fighters::squadron_size(&carrier.sde, fighter.type_id).is_some()
                    && carrier.sde.types.get(fighter.type_id).is_some_and(|kind| effect.modifiers().iter().any(|modifier|
                        modifier.modifying == bonus_attr && modifier.modified == rearm_attr && modifier.skill.is_some_and(|skill|
                            infinity_core::consts::dogma::ATTR_REQUIRED_SKILLS.iter().any(|attr| kind.attribute(*attr) == Some(f64::from(skill))))))
            }).map(|fighter| (ship.type_id, fighter.type_id))).expect("published hull and fighter with a real rearm bonus");
        carrier.db.execute("UPDATE game.items SET type_id=$2 WHERE item_id=$1", &[&carrier.ship, &ship_type]).await.unwrap();
        let skill = carrier.sde.types.iter().find(|kind| kind.type_id == 76355).expect("Concord Carrier skill").type_id;
        carrier.set_skill(skill, 0).await;
        let empty = Value::Dict(vec![]);
        let args = [Value::Int(i64::from(ship_type)), Value::Int(i64::from(fighter_type))];
        let call = infinity_service::call::Call { request: None, service: "fighterMgr", method: "GetFighterAbilityRearmPerChargeBonusTime", args: &args, kwargs: &empty, bound: false, bind_params: None };
        let untrained = crate::lua::dispatch(&mut client, &call).await.unwrap().unwrap();
        carrier.set_skill(skill, 1).await;
        let trained = crate::lua::dispatch(&mut client, &call).await.unwrap().unwrap();
        assert!(matches!((&untrained, &trained), (Value::Float(a), Value::Float(b)) if a.is_finite() && b.is_finite() && a != b));
        let forged = [Value::Int(i64::from(ship_type) + 1), Value::Int(i64::from(fighter_type))];
        let call = infinity_service::call::Call { args: &forged, ..call };
        assert!(crate::lua::dispatch(&mut client, &call).await.unwrap().is_err());
        let no_charge = definitions.carrier.iter().find(|fighter| !fighter.slots.iter().any(|slot| slot.slot == 2 && slot.charges.is_some())).expect("fighter without slot-two charges");
        let args = [Value::Int(i64::from(ship_type)), Value::Int(i64::from(no_charge.type_id))];
        let call = infinity_service::call::Call { args: &args, ..call };
        assert_eq!(crate::lua::dispatch(&mut client, &call).await.unwrap().unwrap(), Value::None);
        carrier.ship_type = ship_type;
        carrier.fighter_type = fighter_type;
        carrier.db.execute("UPDATE game.items SET type_id=$2 WHERE item_id=$1", &[&carrier.source(), &fighter_type]).await.unwrap();
        for (skill, level) in infinity_social::skills::requirements::requirements(&carrier.sde, fighter_type) { carrier.set_skill(skill, level).await; }
        let class = crate::services::fit::fighters::class_of(&carrier.sde, fighter_type).unwrap();
        let slots = match class {
            crate::services::fit::fighters::FighterClass::Light => [1.0, 0.0, 0.0],
            crate::services::fit::fighters::FighterClass::Support => [0.0, 1.0, 0.0],
            crate::services::fit::fighters::FighterClass::Heavy => [0.0, 0.0, 1.0],
        };
        for (name, value) in [("fighterLightSlots", slots[0]), ("fighterSupportSlots", slots[1]), ("fighterHeavySlots", slots[2])] {
            let attr = carrier.sde.dogma.attributes_by_name(name).next().unwrap().attribute_id;
            assert!(infinity_storage::dao::items::dogma::set_override(&carrier.db, carrier.ship, attr, value).await.unwrap());
        }
        let source = infinity_service::items::load_items(&carrier.db, &carrier.sde, infinity_storage::dao::items::loading::ItemQuery::Id(carrier.source())).await.unwrap().pop().unwrap();
        let capacity = infinity_service::item_volume::item_volume(&carrier.sde, fighter_type, false, source.quantity, None).unwrap();
        let capacity_attr = carrier.sde.dogma.attributes_by_name("fighterCapacity").next().unwrap().attribute_id;
        assert!(infinity_storage::dao::items::dogma::set_override(&carrier.db, carrier.ship, capacity_attr, capacity).await.unwrap());
        let (sender, _notices) = tokio::sync::mpsc::unbounded_channel();
        let _pilot = fixture::bind_launch_pilot(&world, &carrier, sender).await;
        let squadron = fixture::launch_in_space(&carrier, &world, 159).await;
        let quote_args = [Value::Int(i64::from(ship_type)), Value::Int(i64::from(fighter_type))];
        let quote_call = infinity_service::call::Call { request: None, service: "fighterMgr", method: "GetFighterAbilityRearmPerChargeBonusTime", args: &quote_args, kwargs: &empty, bound: false, bind_params: None };
        let Value::Float(quoted) = crate::lua::dispatch(&mut client, &quote_call).await.unwrap().unwrap() else { panic!("missing charged slot quote") };
        let spec = definitions.carrier.iter().find(|spec| spec.type_id == fighter_type).unwrap().clone();
        let sde = carrier.sde.clone();
        let (duration, refuel) = world.with(carrier.system, move |system| {
            let mut snapshot = system.combat_condition_snapshot(squadron).unwrap();
            let first = &mut snapshot.health.squadron_mut().unwrap().members_mut()[0];
            let resource = first.slots[2].as_mut().unwrap();
            resource.remaining = Some(resource.remaining.unwrap() - 1);
            system.with_combat_fit(squadron, |fit, key, _| {
                let refuel_attr = sde.dogma.attributes_by_name("fighterRefuelingTime").next().unwrap().attribute_id;
                (super::super::returning::service_duration_ms(&fit.dogma, key, &sde, &spec, &snapshot).unwrap(), fit.dogma.value(key, refuel_attr))
            }).unwrap()
        }).await.unwrap();
        assert_eq!(duration, refuel.max(infinity_core::time::seconds_to_ms_f64(quoted)));
    }).await;
    world.fighters_close_public();
    world.fighters_drain().await;
    fixture::cleanup(&carrier).await;
    if let Err(panic) = outcome { std::panic::resume_unwind(panic); }
}

