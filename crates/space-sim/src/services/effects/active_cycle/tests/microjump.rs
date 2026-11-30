//! Micro jump consumers through real dogmaIM activation: shared reactivation
//! records, capital passenger budgets, siege admission, source cancellation,
//! and native landing restrictions through actual warp and micro jump gates.
//! The ordinary family test additionally covers cruising passenger velocity.
use infinity_core::time::{now_ms};
use super::*;
use infinity_dogma::Key;
use infinity_core::consts::dogma::{ATTR_CAPACITOR_CAPACITY, ATTR_DURATION, ATTR_REACTIVATION_DELAY,
    ATTR_RECHARGE_RATE, ATTR_SIGNATURE_RADIUS, ATTR_WARP_SCRAMBLE_STATUS, EFFECT_MICRO_JUMP_DRIVE,
    EFFECT_MICRO_JUMP_PORTAL, EFFECT_MICRO_JUMP_PORTAL_CAPITAL, EFFECT_SIEGE, ATTR_CONSUMPTION_TYPE,
    ATTR_CONSUMPTION_QUANTITY};


/// Apply `f(ship, capacity, tau, now)` on the ship's resident capacitor tuple
/// inside one actor turn.
async fn capacitor_with(space: &InSpace, f: impl Fn(i64, f64, f64, i64) + Send + 'static) {
    let (system, ship) = (space.system, space.fixture.ship);
    space.client.world.with(system, move |s| {
        let (capacity, tau) = s.resident_fit(ship, |fit, _|
            (fit.dogma.value(Key::Ship, ATTR_CAPACITOR_CAPACITY), fit.dogma.value(Key::Ship, ATTR_RECHARGE_RATE)))
            .expect("resident capacitor");
        f(ship, capacity, tau, infinity_core::time::filetime_now());
    }).await.unwrap();
}

/// Both ordinary micro jump consumers run the tracked activation end to end:
/// one Godma start at acceptance, the family's real displacement at the
/// generic end, one stop, then the delay captured at acceptance gates
/// reactivation until its deadline.
#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run serially"]
async fn accepted_micro_jump_ends_once_and_gates_reactivation() {
    for effect in [EFFECT_MICRO_JUMP_DRIVE, EFFECT_MICRO_JUMP_PORTAL] {
        scenario_in(effect, &[(ATTR_REACTIVATION_DELAY, DELAY_MS)], &[], nullsec_system, async |space, sde, db| {
            let (system, module, ship) = (space.system, space.module, space.fixture.ship);
            let name = effect_name(sde, effect);
            let module_type = module_type(sde, effect);
            let activate = activate_args(space, &name);
            let before = space.client.world.ball(system, ship).await.expect("source ball").pos;
            let _ = drain(&mut space.rx);
            // An offensive effect's activation admission requires a confirmed
            // safety preference; initialize it through the shared write path.
            if sde.dogma.effect(effect).is_some_and(|effect| effect.is_offensive) {
                crate::services::crimewatch::control::set_safety(db, &space.client.world, space.fixture.character,
                    crate::services::crimewatch::control::SafetyLevel::Full).await.unwrap();
            }
            effects_fixture::dogma_call(&mut space.client, "Activate", &activate).await
                .unwrap_or_else(|error| panic!("Activate {name} (effect {effect}) on module {module} type {module_type}: {error:?}"));
            until(&space.client.world, system, 5_000, || matches!(record(module), Record::Running)).await;
            let ev = drain(&mut space.rx);
            assert_eq!(godma(&ev, module, i64::from(effect), 1), 1, "one start at acceptance");
            // The delay is frozen at capture: a later effective change does not
            // move this run's deadline.
            item_dogma::set_override(db, module, ATTR_REACTIVATION_DELAY, DELAY_MS * 4.0).await.unwrap();
            effects_fixture::publish_fit(db, &space.client.world, system, space.fixture.character, ship).await;
            until(&space.client.world, system, 5_000, || matches!(record(module), Record::Cooling { .. })).await;
            let Some(&ActiveCycle::Cooling { stopped, deadline }) = combat::state().active_cycles.get(&module) else { panic!("cooling record") };
            assert_eq!(deadline - stopped, DELAY_MS as i64, "deadline froze the delay captured at acceptance");
            let ev = drain(&mut space.rx);
            assert_eq!(godma(&ev, module, i64::from(effect), 0), 1, "one stop");
            assert_eq!(godma(&ev, module, i64::from(effect), 1), 0, "no second start");
            let after = space.client.world.ball(system, ship).await.expect("source ball").pos;
            assert!(crate::space::dist(after, before) > 10_000.0, "the family end still runs its ~100 km displacement");
            let Err(infinity_service::call::CallError::User { msg, dict }) = effects_fixture::dogma_call(&mut space.client, "Activate", &activate).await
                else { panic!("cooling activation must refuse") };
            assert_eq!(msg, messages::MSG_MODULE_REACTIVATION_DELAYED);
            assert!(dict.iter().find(|(k, _)| k == "delay").and_then(|(_, v)| v.as_float()).is_some_and(|delay| delay > 0.0));
            assert!(dict.iter().find(|(k, _)| k == "timeSinceLastStop").and_then(|(_, v)| v.as_int()).is_some_and(|ms| ms >= 0));
            assert_eq!(record(module), Record::Cooling { deadline }, "the refusal keeps the deadline");
            let ev = drain(&mut space.rx);
            assert_eq!(godma(&ev, module, i64::from(effect), 1), 0, "the refusal emits no start");
            until(&space.client.world, system, 5_000, || now_ms() >= deadline).await;
            effects_fixture::dogma_call(&mut space.client, "Activate", &activate).await
                .unwrap_or_else(|error| panic!("reactivate {name} (effect {effect}) on module {module} type {module_type} after the delay: {error:?}"));
            until(&space.client.world, system, 5_000, || matches!(record(module), Record::Running)).await;
        }).await;
    }
}

/// A refused begin cancels the Pending record without cooling: no accepted
/// Godma start, no stop and the same module activates after the cause clears.
#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run serially"]
async fn refused_micro_jump_begin_leaves_no_cooldown() {
    scenario_in(EFFECT_MICRO_JUMP_DRIVE, &[(ATTR_REACTIVATION_DELAY, DELAY_MS)], &[], nullsec_system, async |space, sde, db| {
        let (system, module, ship) = (space.system, space.module, space.fixture.ship);
        let name = effect_name(sde, EFFECT_MICRO_JUMP_DRIVE);
        let module_type = module_type(sde, EFFECT_MICRO_JUMP_DRIVE);
        let activate = activate_args(space, &name);
        // A near-zero effective recharge keeps the drained level below the
        // cycle cost for the whole begin window, whatever the RPC latency.
        item_dogma::set_override(db, ship, ATTR_RECHARGE_RATE, 1e12).await.unwrap();
        effects_fixture::publish_fit(db, &space.client.world, system, space.fixture.character, ship).await;
        // Drain the actor capacitor below the module's cycle cost before the
        // admitted cycle begins.
        capacitor_with(space, |ship, capacity, tau, now| {
            combat::groups_health::drain_warp_capacitor(ship, capacity, tau, capacity, now);
        }).await;
        let _ = drain(&mut space.rx);
        effects_fixture::dogma_call(&mut space.client, "Activate", &activate).await
            .unwrap_or_else(|error| panic!("Activate {name} on module {module} type {module_type}: {error:?}"));
        until(&space.client.world, system, 5_000, || matches!(record(module), Record::None)).await;
        let ev = drain(&mut space.rx);
        assert!(ev.iter().any(|(name, args)| name == "OnEffectMessage" && args.first() == Some(&Value::str("NotEnoughCharge"))),
            "capacitor refusal reaches the client");
        assert_eq!(godma(&ev, module, i64::from(EFFECT_MICRO_JUMP_DRIVE), 1), 0, "no accepted start");
        assert_eq!(godma(&ev, module, i64::from(EFFECT_MICRO_JUMP_DRIVE), 0), 0, "no stop");
        capacitor_with(space, |ship, capacity, tau, now| {
            combat::groups_health::fill_capacitor(ship, capacity, tau, now);
        }).await;
        effects_fixture::dogma_call(&mut space.client, "Activate", &activate).await
            .unwrap_or_else(|error| panic!("Activate {name} on module {module} type {module_type} after refill: {error:?}"));
        until(&space.client.world, system, 5_000, || matches!(record(module), Record::Running)).await;
    }).await;
}

/// An accepted spool whose source is blocked before the generic end still
/// closes through the shared terminal: no displacement, one stop, the
/// activation signature bloom reverts and the cooling deadline stands.
#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run serially"]
async fn blocked_after_acceptance_still_cools_down() {
    scenario_in(EFFECT_MICRO_JUMP_DRIVE,
        &[(ATTR_DURATION, 3_000.0), (ATTR_REACTIVATION_DELAY, DELAY_MS)], &[], nullsec_system, async |space, sde, db| {
        let (system, module, ship) = (space.system, space.module, space.fixture.ship);
        let name = effect_name(sde, EFFECT_MICRO_JUMP_DRIVE);
        let module_type = module_type(sde, EFFECT_MICRO_JUMP_DRIVE);
        let activate = activate_args(space, &name);
        let base_signature = fitted_attr(&mut space.client, ship, ATTR_SIGNATURE_RADIUS).await;
        let _ = drain(&mut space.rx);
        effects_fixture::dogma_call(&mut space.client, "Activate", &activate).await
            .unwrap_or_else(|error| panic!("Activate {name} on module {module} type {module_type}: {error:?}"));
        until(&space.client.world, system, 5_000, || matches!(record(module), Record::Running)).await;
        assert!(fitted_attr(&mut space.client, ship, ATTR_SIGNATURE_RADIUS).await > base_signature,
            "the accepted activation publishes its signature bloom");
        // Scramble the source inside its spool: the family end refuses the
        // displacement but the accepted run still reaches the terminal.
        item_dogma::set_override(db, ship, ATTR_WARP_SCRAMBLE_STATUS, 1.0).await.unwrap();
        effects_fixture::publish_fit(db, &space.client.world, system, space.fixture.character, ship).await;
        let before = space.client.world.ball(system, ship).await.expect("source ball").pos;
        until(&space.client.world, system, 5_000, || matches!(record(module), Record::Cooling { .. })).await;
        let ev = drain(&mut space.rx);
        assert_eq!(godma(&ev, module, i64::from(EFFECT_MICRO_JUMP_DRIVE), 0), 1, "one stop");
        let after = space.client.world.ball(system, ship).await.expect("source ball").pos;
        assert_eq!(after, before, "the blocked end does not displace");
        assert_eq!(fitted_attr(&mut space.client, ship, ATTR_SIGNATURE_RADIUS).await, base_signature,
            "the terminal reverts the signature bloom");
        let Some(&ActiveCycle::Cooling { stopped, deadline }) = combat::state().active_cycles.get(&module) else { panic!("cooling record") };
        assert_eq!(deadline - stopped, DELAY_MS as i64, "blocked accepted runs still cool down");
        // The scram admission runs before the cooldown admission; clear it so
        // the retry reaches the deadline refusal.
        item_dogma::set_override(db, ship, ATTR_WARP_SCRAMBLE_STATUS, 0.0).await.unwrap();
        effects_fixture::publish_fit(db, &space.client.world, system, space.fixture.character, ship).await;
        let Err(infinity_service::call::CallError::User { msg, .. }) = effects_fixture::dogma_call(&mut space.client, "Activate", &activate).await
            else { panic!("cooling activation must refuse") };
        assert_eq!(msg, messages::MSG_MODULE_REACTIVATION_DELAYED);
    }).await;
}

/// Preserve the shared bounded wait while reporting the failed lifecycle
/// phase and the real effect messages rather than losing them at teardown.
async fn capital_phase(space: &mut InSpace, phase: &str, cooling: bool) {
    let module = space.module;
    let result = crate::tests::catch_scenario(until(&space.client.world, space.system, 5_000, || {
        if cooling { matches!(record(module), Record::Cooling { .. }) } else { matches!(record(module), Record::Running) }
    })).await;
    assert!(result.is_ok(), "{phase}: module {module}, record {:?}, notifications {:?}",
        record(module), drain(&mut space.rx));
}

/// Real generator and siege activations: the source is free, ordinary and
/// capital budgets are independent, siege's own warp lock is not a hostile
/// scram, and only moved ships receive the expiring landing restriction.
#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run serially"]
async fn capital_field_carries_siege_and_separate_budget_then_releases_landing_scram() {
    use infinity_core::consts::FLAG_CARGO;
    scenario_in(EFFECT_MICRO_JUMP_PORTAL_CAPITAL,
        &[(ATTR_REACTIVATION_DELAY, DELAY_MS), (2832, 1.0), (5686, 1.0), (5687, 5_000.0)],
        &[], nullsec_system, async |space, sde, db| {
        let (system, ship, module) = (space.system, space.fixture.ship, space.module);
        let world = space.client.world.clone();
        let siege_type = module_type(sde, EFFECT_SIEGE);
        let siege_data = sde.types.get(siege_type).unwrap();
        let fuel_type = siege_data.attribute(ATTR_CONSUMPTION_TYPE).unwrap() as i32;
        let fuel_quantity = siege_data.attribute(ATTR_CONSUMPTION_QUANTITY).unwrap().ceil() as i64;
        let fuel = ShipItemSpec { type_id: fuel_type, flag_id: FLAG_CARGO, quantity: fuel_quantity,
            singleton: false, online: false, attributes: &[] };
        // Tactical Weapon Reconfiguration subtracts fuel units, rather than
        // scaling them; keep the real module quantity instead of overriding it
        // below that trained reduction.
        let mut siege = in_space(db, sde, siege_type, EFFECT_SIEGE,
            &[(ATTR_DURATION, 60_000.0)], &[fuel], Some(system), Some(&world)).await;
        let drive_type = module_type(sde, EFFECT_MICRO_JUMP_DRIVE);
        let mut first = in_space(db, sde, drive_type, EFFECT_MICRO_JUMP_DRIVE,
            &[(ATTR_REACTIVATION_DELAY, DELAY_MS)], &[], Some(system), Some(&world)).await;
        let mut second = in_space(db, sde, drive_type, EFFECT_MICRO_JUMP_DRIVE,
            &[(ATTR_REACTIVATION_DELAY, DELAY_MS)], &[], Some(system), Some(&world)).await;
        let result = crate::tests::catch_scenario(async {
            for character in [space.fixture.character, siege.fixture.character, first.fixture.character, second.fixture.character] {
                crate::services::crimewatch::control::set_safety(db, &world, character,
                    crate::services::crimewatch::control::SafetyLevel::Full).await.unwrap();
            }
            let origin = world.ball(system, ship).await.unwrap().pos;
            for (passenger, offset) in [(&first, 2_000.0), (&second, 4_000.0)] {
                let id = passenger.fixture.ship;
                world.with(system, move |s| s.set_ball_position(id,
                    crate::space::add(origin, [offset, 0.0, 0.0]), |_, _| true)).await.unwrap();
            }
            let siege_ship = siege.fixture.ship;
            world.with(system, move |s| s.set_ball_position(siege_ship,
                crate::space::add(origin, [6_000.0, 0.0, 0.0]), |_, _| true)).await.unwrap();
            world.with(system, move |s| s.command(ship, |ball, _, _| { ball.free = true; Vec::new() })).await.unwrap();
            assert!(world.after(system, 1_100).await);
            let siege_name = effect_name(sde, EFFECT_SIEGE);
            let siege_args = activate_args(&siege, &siege_name);
            effects_fixture::dogma_call(&mut siege.client, "Activate", &siege_args).await.unwrap();
            capital_phase(&mut siege, "siege acceptance before carriage", false).await;
            assert!(world.with(system, move |s| mode_locked(s, siege_ship)).await.unwrap(), "real siege owns its movement lock");
            let ids = [ship, first.fixture.ship, second.fixture.ship, siege_ship];
            let before = world.with(system, move |s| ids.map(|id| s.ball(id).unwrap().pos)).await.unwrap();
            let name = effect_name(sde, EFFECT_MICRO_JUMP_PORTAL_CAPITAL);
            let args = activate_args(space, &name);
            let signature = fitted_attr(&mut space.client, ship, ATTR_SIGNATURE_RADIUS).await;
            let _ = drain(&mut space.rx);
            effects_fixture::dogma_call(&mut space.client, "Activate", &args).await.unwrap();
            capital_phase(space, "capital initial acceptance", false).await;
            assert!(fitted_attr(&mut space.client, ship, ATTR_SIGNATURE_RADIUS).await > signature);
            capital_phase(space, "capital initial completion", true).await;
            let after = world.with(system, move |s| ids.map(|id| s.ball(id).unwrap().pos)).await.unwrap();
            let displacement = crate::space::sub(after[0], before[0]);
            assert!(crate::space::dist(after[0], before[0]) > 100_000.0);
            assert_eq!(crate::space::sub(after[3], before[3]), displacement, "siege passenger shares displacement");
            let ordinary = [1, 2].into_iter().filter(|&i| crate::space::dist(after[i], before[i]) > 100_000.0).collect::<Vec<_>>();
            assert_eq!(ordinary.len(), 1, "ordinary budget excludes source and siege passenger");
            let moved = ordinary[0];
            let stayed = if moved == 1 { 2 } else { 1 };
            assert_eq!(after[stayed], before[stayed]);
            assert_eq!(fitted_attr(&mut space.client, ship, ATTR_SIGNATURE_RADIUS).await, signature);
            let ev = drain(&mut space.rx);
            assert_eq!(godma(&ev, module, i64::from(EFFECT_MICRO_JUMP_PORTAL_CAPITAL), 1), 1);
            assert_eq!(godma(&ev, module, i64::from(EFFECT_MICRO_JUMP_PORTAL_CAPITAL), 0), 1);
            assert!(world.with(system, move |s| mode_locked(s, siege_ship)).await.unwrap(), "carriage does not stop siege");
            let blocked = world.with(system, move |s| ids.map(|id|
                s.with_combat_fit(id, |fit, _, _| crate::services::effects::mjd::ship_blocked(&fit.dogma, Key::Ship)).unwrap())).await.unwrap();
            assert!(blocked[0] && blocked[moved] && blocked[3]);
            assert!(!blocked[stayed], "unselected ship gets no landing restriction");
            let identity = infinity_service::identity::Identity::from_session(&space.client.session);
            let destination = crate::space::system::warp::WarpDestination::Ordinary { point: crate::space::add(after[0], [1_000_000_000.0, 0.0, 0.0]), object_radius: None, min_range: 0.0 };
            let warp = crate::services::ship::warp_to(&identity, db, &world, Some(system), destination, None).await;
            assert!(matches!(warp, Err(CallError::User { dict, .. }) if dict == vec![("notify".into(), Value::unicode(messages::effects::WARP_SCRAMBLED))]), "actual warp admission refuses post-scram");
            let Err(CallError::User { dict, .. }) = effects_fixture::dogma_call(&mut space.client, "Activate", &args).await else { panic!("post-scram activation") };
            assert!(dict.iter().any(|(key, value)| key == "notify" && value == &Value::unicode(messages::effects::MICRO_JUMP_BLOCKED)));
            let passenger = if moved == 1 { &mut first } else { &mut second };
            let drive_name = effect_name(sde, EFFECT_MICRO_JUMP_DRIVE);
            let drive_args = activate_args(passenger, &drive_name);
            let Err(CallError::User { dict, .. }) = effects_fixture::dogma_call(&mut passenger.client, "Activate", &drive_args).await
                else { panic!("moved passenger MJD must refuse") };
            assert!(dict.iter().any(|(key, value)| key == "notify" && value == &Value::unicode(messages::effects::MICRO_JUMP_BLOCKED)));
            assert!(world.after(system, 5_100).await);
            let released = world.with(system, move |s| s.with_combat_fit(ship, |fit, _, _|
                !crate::services::effects::mjd::ship_blocked(&fit.dogma, Key::Ship))).await.unwrap().unwrap();
            assert!(released, "actor expiry removes both native collections");
            effects_fixture::dogma_call(&mut passenger.client, "Activate", &drive_args).await.unwrap();
            capital_phase(passenger, "passenger MJD acceptance after landing expiry", false).await;
            effects_fixture::dogma_call(&mut space.client, "Activate", &args).await.unwrap();
            capital_phase(space, "capital reacceptance after landing expiry", false).await;
            crate::services::ship::warp_to(&identity, db, &world, Some(system), destination, None).await.unwrap();
            assert!(world.after(system, 1_100).await);
            assert_eq!(world.ball(system, ship).await.unwrap().mode, crate::space::MODE_WARP);
        }).await;
        teardown(db, siege).await;
        teardown(db, first).await;
        teardown(db, second).await;
        result.unwrap();
    }).await;
}

/// Source rejection and cancellation run the real lifecycle; passengers must
/// never move when the principal cannot complete its spool.
#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run serially"]
async fn capital_field_refusal_and_cancel_leave_passengers_behind() {
    use crate::services::tests::fixture::{create_ship, cleanup_ship, ShipLocation};
    use infinity_core::consts::CATEGORY_SHIP;
    for cancel in [false, true] {
        scenario_in(EFFECT_MICRO_JUMP_PORTAL_CAPITAL,
            &[(ATTR_DURATION, 3_000.0), (ATTR_REACTIVATION_DELAY, DELAY_MS),
                (infinity_core::consts::dogma::ATTR_DISALLOW_EARLY_DEACTIVATION, 0.0)],
            &[], nullsec_system, async |space, sde, db| {
            let (system, ship, module) = (space.system, space.fixture.ship, space.module);
            let world = space.client.world.clone();
            let hull = sde.types.iter().find(|ty| ty.published == Some(true) && ty.category_id == Some(CATEGORY_SHIP)
                && crate::services::effects::mjfg::hull_eligible(ty.category_id, ty.group_id)).unwrap().type_id;
            let passenger = create_ship(db, hull, ShipLocation::Space { system }, &[]).await.unwrap();
            let result = crate::tests::catch_scenario(async {
                let origin = world.ball(system, ship).await.unwrap().pos;
                effects_fixture::admit(db, &world, system, effects_fixture::ball(passenger.ship, hull,
                    passenger.character, Some(passenger.character), origin[0] + 2_000.0)).await;
                crate::services::crimewatch::control::set_safety(db, &world, space.fixture.character,
                    crate::services::crimewatch::control::SafetyLevel::Full).await.unwrap();
                let name = effect_name(sde, EFFECT_MICRO_JUMP_PORTAL_CAPITAL);
                let args = activate_args(space, &name);
                item_dogma::set_override(db, ship, ATTR_WARP_SCRAMBLE_STATUS, 1.0).await.unwrap();
                effects_fixture::publish_fit(db, &world, system, space.fixture.character, ship).await;
                assert!(matches!(effects_fixture::dogma_call(&mut space.client, "Activate", &args).await, Err(CallError::User { .. })));
                assert_eq!(record(module), Record::None, "refused principal never starts cooldown");
                item_dogma::set_override(db, ship, ATTR_WARP_SCRAMBLE_STATUS, 0.0).await.unwrap();
                effects_fixture::publish_fit(db, &world, system, space.fixture.character, ship).await;
                let signature = fitted_attr(&mut space.client, ship, ATTR_SIGNATURE_RADIUS).await;
                effects_fixture::dogma_call(&mut space.client, "Activate", &args).await.unwrap();
                until(&world, system, 5_000, || matches!(record(module), Record::Running)).await;
                let passenger_ship = passenger.ship;
                let before = world.with(system, move |s| [s.ball(ship).unwrap().pos, s.ball(passenger_ship).unwrap().pos]).await.unwrap();
                if cancel {
                    effects_fixture::dogma_call(&mut space.client, "Deactivate",
                        &[Value::Int(module), Value::str(&name)]).await.unwrap();
                } else {
                    item_dogma::set_override(db, ship, ATTR_WARP_SCRAMBLE_STATUS, 1.0).await.unwrap();
                    effects_fixture::publish_fit(db, &world, system, space.fixture.character, ship).await;
                }
                until(&world, system, 6_000, || matches!(record(module), Record::Cooling { .. })).await;
                let after = world.with(system, move |s| {
                    assert!(s.runtime_collection_state(infinity_dogma::runtime::RuntimeReceiverKey::Ship(passenger_ship)).is_empty());
                    [s.ball(ship).unwrap().pos, s.ball(passenger_ship).unwrap().pos]
                }).await.unwrap();
                assert_eq!(after, before, "principal failure leaves every passenger behind");
                assert_eq!(fitted_attr(&mut space.client, ship, ATTR_SIGNATURE_RADIUS).await, signature);
            }).await;
            cleanup_ship(db, Some(&world), passenger).await.unwrap();
            result.unwrap();
        }).await;
    }
}
