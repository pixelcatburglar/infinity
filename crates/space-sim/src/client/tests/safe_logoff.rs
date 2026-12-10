//! Real root/TCP/actor safe-logoff player flows and immutable wire evidence.
//! Mirrors menuFunctions.SafeLogoff and safeLogoffTimer; shared service fixtures
//! own durable rows. This does not execute a graphical client or a login handshake.
use super::*;
use serde_json::{json, Value as Json};
use crate::services::tests::fixture::ShipFixture;
pub(super) mod fixture;
use super::packet_capture::{Capture, Plan, SAFE_LOGOFF};
use fixture::Rig;

// Independently authored client localization expectations, not production constants.
const MOVEMENT: &str = "UI/Inflight/SafeLogoff/ConditionShipOrbitingOrKeepingAtRange";
const ABORT_MOVEMENT: &str = "UI/Inflight/SafeLogoff/AbortShipMovement";
const ABORT_TARGET: &str = "UI/Inflight/SafeLogoff/AbortShipTargeting";
const ABORT_TARGETED: &str = "UI/Inflight/SafeLogoff/AbortShipTargeted";
const ABORT_DAMAGE: &str = "UI/Inflight/SafeLogoff/AbortPvpTimer";
// Independently require the production default, without shortening actor timers.
const COUNTDOWN_SECONDS: i64 = 30;
// Let the real actor process the cancelled lease beyond its original deadline.
const PAST_DEADLINE_SECONDS: f64 = 31.0;

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; one exact per process"]
async fn blocked_conditions_and_manual_abort_keep_tcp_alive() {
    let rig = Rig::new().await;
    let result = crate::tests::catch_scenario(async {
        let mut peer = rig.login(0).await;
        let target = rig.login(1).await;
        let mut plan = Plan::new();
        plan.call("blocked", peer.account, "SafeLogoff", json!([MOVEMENT]));
        plan.call("start", peer.account, "SafeLogoff", json!([]));
        plan.started(peer.account, 1, rig.deadline_bounds().await);
        plan.call("abort", peer.account, "AbortSafeLogoff", Json::Null);
        plan.call("abort-again", peer.account, "AbortSafeLogoff", Json::Null);
        plan.state("alive-after-abort", peer.account, json!({"alive":true,"eof":false,"ball_present":true,"presence":true,"session_current":true}));
        plan.call("recheck", peer.account, "SafeLogoff", json!([]));
        plan.started(peer.account, 2, rig.deadline_bounds().await);
        plan.notice(peer.account, 3, "OnSafeLogoffFailed", json!([[MOVEMENT]]));
        plan.state("deadline-actor-orbit", peer.account, json!({"orbiting":true}));
        plan.state("alive-after-recheck", peer.account, json!({"alive":true,"eof":false,"ball_present":true,"presence":true,"session_current":true}));
        let mut capture = Capture::freeze(SAFE_LOGOFF, "blocked_conditions_and_manual_abort_keep_tcp_alive", "client::tests::safe_logoff::blocked_conditions_and_manual_abort_keep_tcp_alive", plan);
        peer.action("beyonce", "CmdOrbit", vec![Value::Int(rig.ships[1].ship), Value::Float(1000.0)], &mut capture).await;
        assert!(rig.world.after(rig.system, 1100).await);
        peer.topic("blocked", "SafeLogoff", &mut capture).await;
        assert!(!peer.notices.iter().any(|(n, _)| n == "OnSafeLogoffTimerStarted"));
        peer.action("beyonce", "CmdStop", vec![], &mut capture).await;
        assert!(rig.world.after(rig.system, 1100).await);
        peer.start("start", &rig, &mut capture).await;
        peer.topic("abort", "AbortSafeLogoff", &mut capture).await;
        peer.topic("abort-again", "AbortSafeLogoff", &mut capture).await;
        assert!(rig.world.after(rig.system, infinity_core::time::seconds_to_ms(PAST_DEADLINE_SECONDS)).await);
        peer.alive(&rig, "alive-after-abort", &mut capture).await;
        peer.start("recheck", &rig, &mut capture).await;
        let ship = rig.ships[0].ship;
        let target_ship = rig.ships[1].ship;
        // A server-owned queued motion is not another player navigation RPC:
        // it changes a real ball through the action queue without cancelling
        // the lease at player-action admission, exercising the final recheck.
        rig.world.schedule(rig.system, 500, move |s| s.command(ship, move |ball, stamp, s|
            crate::space::system::navigation::NavigationCommand::Orbit { target:target_ship, range:1000.0 }.apply(ball, stamp, s)));
        peer.until_notices(3, &mut capture).await;
        capture.state("deadline-actor-orbit", peer.account, json!({"orbiting":rig.world.ball(rig.system,ship).await.is_some_and(|b|b.mode==crate::space::MODE_ORBIT)}));
        peer.alive(&rig, "alive-after-recheck", &mut capture).await;
        peer.action("beyonce", "CmdStop", vec![], &mut capture).await;
        capture.finish();
        peer.close().await;
        target.close().await;
    }).await;
    rig.cleanup().await;
    if let Err(error) = result { std::panic::resume_unwind(error); }
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; one exact per process"]
async fn movement_combat_and_lock_interrupt_countdown() {
    let rig = Rig::new().await;
    let result = crate::tests::catch_scenario(async {
        let mut a = rig.login(0).await;
        let mut b = rig.login(1).await;
        let bounds = rig.deadline_bounds().await;
        let mut plan = Plan::new();
        for (id, index, reason) in [("movement", 1, ABORT_MOVEMENT), ("lock", 3, ABORT_TARGET), ("damage", 5, ABORT_DAMAGE)] {
            plan.call(id, a.account, "SafeLogoff", json!([]));
            plan.started(a.account, index, bounds);
            plan.notice(a.account, index + 1, "OnSafeLogoffAborted", json!([reason]));
        }
        plan.call("targeted", b.account, "SafeLogoff", json!([]));
        plan.started(b.account, 1, bounds);
        plan.notice(b.account, 2, "OnSafeLogoffAborted", json!([ABORT_TARGETED]));
        plan.state("alive-after-interrupts", a.account, json!({"alive":true,"eof":false,"ball_present":true,"presence":true,"session_current":true}));
        plan.state("target-alive", b.account, json!({"alive":true,"eof":false,"ball_present":true,"presence":true,"session_current":true}));
        plan.state("damage-applied", a.account, json!({"dealt":1.0,"lethal":false}));
        let mut capture = Capture::freeze(SAFE_LOGOFF, "movement_combat_and_lock_interrupt_countdown", "client::tests::safe_logoff::movement_combat_and_lock_interrupt_countdown", plan);
        a.start("movement", &rig, &mut capture).await;
        a.action("beyonce", "CmdGotoDirection", vec![Value::Float(1.0), Value::Float(0.0), Value::Float(0.0)], &mut capture).await;
        a.until_notices(2, &mut capture).await;
        a.action("beyonce", "CmdStop", vec![], &mut capture).await;
        a.start("lock", &rig, &mut capture).await;
        b.start("targeted", &rig, &mut capture).await;
        a.action("dogmaIM", "AddTarget", vec![Value::Int(rig.ships[1].ship)], &mut capture).await;
        a.until_notices(4, &mut capture).await;
        b.until_notices(2, &mut capture).await;
        a.action("dogmaIM", "RemoveTarget", vec![Value::Int(rig.ships[1].ship)], &mut capture).await;
        a.start("damage", &rig, &mut capture).await;
        let ship = rig.ships[0].ship;
        let db = rig.db.clone();
        let system = rig.system;
        let attacker = rig.ships[1].character;
        let attacker_ship = rig.ships[1].ship;
        let outcome = rig.world.with(system, move |s| {
            let generation = crate::space::targeting::next_generation();
            let facts = s.prepare_combat_source(attacker_ship, None, None, None,
                infinity_service::facts::FactOrigin::Natural, generation, 1, 1,
                move |s| s.pilot_ball(attacker).is_some_and(|ball| ball.id == attacker_ship)).unwrap();
            let result = crate::services::combat::damage::apply_flat_damage_in_actor(
                s, &db, system, ship, 1.0, crate::services::combat::damage::DamageSource {
                    attacker_id: Some(attacker), attacker_ball_id: Some(attacker_ship), source_ship_id: Some(attacker_ship),
                    facts: Some(facts), ..Default::default()
                });
            s.retire_combat_source(generation).unwrap();
            result
        }).await.unwrap().unwrap().unwrap();
        assert!(outcome.1.is_none(), "nonlethal damage must not create a loss receipt");
        capture.state("damage-applied", a.account, json!({"dealt":outcome.0.dealt,"lethal":outcome.0.lethal}));
        a.until_notices(6, &mut capture).await;
        assert!(rig.world.after(system, infinity_core::time::seconds_to_ms(PAST_DEADLINE_SECONDS)).await);
        a.alive(&rig, "alive-after-interrupts", &mut capture).await;
        b.alive(&rig, "target-alive", &mut capture).await;
        capture.finish();
        a.close().await;
        b.close().await;
    }).await;
    rig.cleanup().await;
    if let Err(error) = result { std::panic::resume_unwind(error); }
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; one exact per process"]
async fn completion_persists_position_closes_tcp_and_stale_timer_cannot_relogoff() {
    let rig = Rig::new().await;
    let result = crate::tests::catch_scenario(async {
        let mut peer = rig.login(0).await;
        let account = peer.account;
        let position = [1.0e15, 2.0e6, 0.0];
        let mut plan = Plan::new();
        plan.call("complete", account, "SafeLogoff", json!([]));
        plan.started(account, 1, rig.deadline_bounds().await);
        plan.notice(account, 2, "OnSafeLogoffActivated", json!([]));
        plan.state("completed", account, json!({"eof":true,"activation_before_eof":true,"ball_present":false,"presence":false,"saved_position":position,"logoff_events":1}));
        plan.call("old-countdown", account, "SafeLogoff", json!([]));
        // Continue the same account stream across replacement transports.
        plan.started(account, 3, rig.deadline_bounds().await);
        plan.state("relogin-survives-old-deadline", account, json!({"alive":true,"eof":false,"ball_present":true,"presence":true,"session_current":true}));
        let mut capture = Capture::freeze(SAFE_LOGOFF, "completion_persists_position_closes_tcp_and_stale_timer_cannot_relogoff", "client::tests::safe_logoff::completion_persists_position_closes_tcp_and_stale_timer_cannot_relogoff", plan);
        let ship = rig.ships[0].ship;
        rig.world.with(rig.system, move |s| s.set_ball_position(ship, position, |_, _| true)).await.unwrap();
        peer.start("complete", &rig, &mut capture).await;
        peer.eof(&mut capture).await;
        peer.finish_run().await;
        let row = infinity_storage::dao::items::social::position(&rig.db, ship).await.unwrap().unwrap();
        let saved = [row.x, row.y, row.z];
        let events = crate::db::outbox::tests::events(&rig.db, "CharacterLoggedOff", rig.ships[0].character).await;
        capture.state("completed", account, json!({"eof":true,"activation_before_eof":peer.notices.last().is_some_and(|(name,_)|name=="OnSafeLogoffActivated"),"ball_present":rig.world.ball(rig.system,ship).await.is_some(),"presence":rig.world.online_session(rig.ships[0].character).is_some(),"saved_position":saved,"logoff_events":events.len()}));
        let mut old = rig.login(0).await;
        old.notice_index = 2;
        old.start("old-countdown", &rig, &mut capture).await;
        old.close().await;
        let mut replacement = rig.login(0).await;
        assert!(rig.world.after(rig.system, infinity_core::time::seconds_to_ms(PAST_DEADLINE_SECONDS)).await);
        replacement.alive(&rig, "relogin-survives-old-deadline", &mut capture).await;
        capture.finish();
        replacement.close().await;
    }).await;
    rig.cleanup().await;
    if let Err(error) = result { std::panic::resume_unwind(error); }
}
