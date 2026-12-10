use std::{collections::HashSet, future::Future, task::Poll};
use marshal::Value;
use infinity_core::{consts::{*, dogma::*}};
use crate::{services::{fit::{Fit}, effects::{EffectKind, registry}}, space::drone::DroneOrder}; use infinity_service::call::Call;
use infinity_dogma::Key;
use infinity_storage::dao::{items::repairable_ship as custody, repairable_ship as recovery};
use crate::services::combat::damage;
use super::fixture::Fixture;

async fn catch_scenario(future: impl Future<Output = ()>) -> std::thread::Result<()> {
    let mut future = std::pin::pin!(future);
    std::future::poll_fn(|cx| match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| future.as_mut().poll(cx))) {
        Ok(Poll::Ready(())) => Poll::Ready(Ok(())),
        Ok(Poll::Pending) => Poll::Pending,
        Err(panic) => Poll::Ready(Err(panic)),
    }).await
}


fn combat_type(f: &Fixture) -> i32 {
    f.sde.types.iter().find(|t| t.published == Some(true) && t.category_id == Some(CATEGORY_DRONE)
        && t.group_id.is_some_and(|group| f.sde.repairable_ship.enters_recovery(t.type_id, group, CATEGORY_DRONE)
            && !f.sde.repairable_ship.unrepairable(CATEGORY_DRONE, group, t.type_id))
        && t.attribute(ATTR_DRONE_BANDWIDTH_USED).is_some_and(|v| v > 0.0)
        && t.effects().iter().any(|e| registry::resolve(&f.sde, e.effect_id).is_some_and(|e| e.kind == EffectKind::Turret)))
        .expect("published turret drone").type_id
}

async fn returned(f: &Fixture, ids: &[i64]) {
    tokio::time::timeout(std::time::Duration::from_secs(30), async {
        loop {
            let count: i64 = f.db.query_one("SELECT count(*) FROM game.items WHERE item_id=ANY($1) AND owner_id=$2 AND location_id=$3 AND flag_id=$4 AND singleton", &[&ids, &f.owner, &f.ship, &FLAG_DRONE_BAY]).await.unwrap().get("count");
            if count == ids.len() as i64 { break; }
            assert!(f.world.after(f.system, 100).await);
        }
    }).await.expect("drone return contact");
    for &id in ids { assert!(f.world.ball(f.system, id).await.is_none()); }
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with real SDE"]
async fn launch_limits_and_return_are_inventory_backed() {
    let mut f = Fixture::new().await;
    let result = catch_scenario(async {
    let ty = combat_type(&f);
    crate::services::drones::tests::fixture::train_drone(&f.db, &f.sde, &f.world, f.owner, ty).await;
    let source = f.drone(ty, 5, false).await;
    let fit = Fit::drone(&f.db, f.sde.clone(), f.owner, source).await.ok().unwrap();
    assert_eq!(fit.dogma.value(Key::Char, ATTR_MAX_ACTIVE_DRONES), 5.0);
    let bandwidth = fit.dogma.value(Key::Drone(source), ATTR_DRONE_BANDWIDTH_USED);
    assert!(bandwidth > 0.0);
    f.set(f.ship, ATTR_DRONE_BANDWIDTH, 4.0 * bandwidth).await;
    f.set(f.ship, ATTR_DRONE_CAPACITY, 1_000_000.0).await;
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    f.world.register_pilot(f.owner, tx);
    let args = [Value::list([Value::tuple([Value::Int(source), Value::Int(5)])]), Value::None, Value::Bool(false)];
    let Value::Dict(refused) = f.call("ship", "LaunchDrones", &args).await.ok().unwrap() else { panic!("launch mapping") };
    let error = Value::list([Value::tuple([Value::str(infinity_core::messages::MSG_CUSTOM_NOTIFY), Value::dict([("notify", Value::unicode(infinity_core::messages::drones::BANDWIDTH_EXCEEDED))])])]);
    assert_eq!(refused, vec![(Value::Int(source), error.clone())]);
    let row = f.db.query_one("SELECT location_id,quantity,singleton FROM game.items WHERE item_id=$1", &[&source]).await.unwrap();
    assert_eq!(row.get::<_, i64>("location_id"), f.ship);
    assert_eq!(row.get::<_, i64>("quantity"), 5);
    assert!(!row.get::<_, bool>("singleton"));
    let ship = f.ship;
    assert_eq!(f.world.with(f.system, move |s| s.drones().filter(|d| d.controller() == Some(ship)).count()).await.unwrap(), 0);
    f.set(f.ship, ATTR_DRONE_BANDWIDTH, 5.0 * bandwidth).await;
    let Value::Dict(rows) = f.call("ship", "LaunchDrones", &args).await.ok().unwrap() else { panic!("launch mapping") };
    let Value::List(values) = &rows[0].1 else { panic!("launch failed: {:?}", rows[0].1) };
    let ids: Vec<i64> = values.iter().map(|v| v.as_int().unwrap()).collect();
    assert_eq!(ids.len(), 5);
    assert_eq!(ids.iter().copied().collect::<HashSet<_>>().len(), 5);
    assert!(ids.contains(&source));
    let system = f.system; let owner = f.owner; let ship = f.ship;
    let actor_ids = ids.clone();
    assert!(f.world.with(system, move |s| s.pilot_ball(owner).is_some_and(|b| b.id == ship) && s.drones().filter(|d| d.controller() == Some(ship)).count() == 5 && actor_ids.iter().all(|id| s.ball(*id).is_some_and(|b| b.char_id.is_none() && b.owner_id == owner))).await.unwrap());
    for id in &ids {
        let row = f.db.query_one("SELECT owner_id,location_id,singleton,quantity,x,y,z FROM game.items WHERE item_id=$1", &[id]).await.unwrap();
        assert_eq!(row.get::<_, i64>("owner_id"), f.owner); assert_eq!(row.get::<_, i64>("location_id"), f.system);
        assert!(row.get::<_, bool>("singleton")); assert_eq!(row.get::<_, i64>("quantity"), 1);
        for col in ["x", "y", "z"] { assert!(row.get::<_, Option<f64>>(col).is_some()); }
    }
    f.set(f.ship, ATTR_DRONE_BANDWIDTH, 6.0 * bandwidth).await;
    let extra = f.drone(ty, 1, false).await;
    let args = [Value::list([Value::tuple([Value::Int(extra), Value::Int(1)])]), Value::None, Value::Bool(false)];
    let Value::Dict(rows) = f.call("ship", "LaunchDrones", &args).await.ok().unwrap() else { panic!("launch mapping") };
    assert_eq!(rows, vec![(Value::Int(extra), error)]);
    assert_eq!(f.db.query_one("SELECT location_id FROM game.items WHERE item_id=$1", &[&extra]).await.unwrap().get::<_, i64>("location_id"), f.ship);
    assert_eq!(f.world.with(system, move |s| s.drones().filter(|d| d.controller() == Some(ship)).count()).await.unwrap(), 5);
    let damaged = ids[0];
    let checkpoint = f.world.with(system, move |s| {
        assert!(s.set_condition_fraction(damaged, 0.5));
        s.combat_condition_snapshot(damaged).unwrap().single().unwrap().clone()
    }).await.unwrap();
    let commands = [Value::list(ids.iter().copied().map(Value::Int))];
    assert_eq!(f.call("entity", "CmdReturnHome", &commands).await.ok().unwrap(), Value::Dict(vec![]));
    assert!(f.world.with(system, { let ids=ids.clone(); move |s| ids.iter().all(|id| s.drone(*id).is_some_and(|d| d.order() == DroneOrder::ReturnHome)) }).await.unwrap());
    assert_eq!(f.db.query_one("SELECT count(*) FROM game.items WHERE item_id=ANY($1) AND location_id=$2", &[&ids, &system]).await.unwrap().get::<_, i64>("count"), 5);
    // Already-controlled own drones are reconnect no-ops with an empty reply.
    assert_eq!(f.call("entity", "CmdReconnectToDrones", &commands).await.ok().unwrap(), Value::Dict(vec![]));
    f.world.with(system, move |s| s.drone_controller_lost(ship)).await.unwrap();
    for id in &ids { assert!(f.world.with(system, { let id=*id; move |s| s.drone(id).is_some_and(|d| d.owner() == owner && d.controller().is_none()) }).await.unwrap()); }
    // Loss delivers the deletion projection; the client's own control-lost
    // event follows it, so the server must not send a second direct one.
    let mut lost = HashSet::new();
    while let Ok((event, args)) = rx.try_recv() {
        assert_ne!(event, "OnDroneControlLost");
        if event == "OnDroneStateChange" && args.get(1) == Some(&Value::None) && args.get(2) == Some(&Value::None) {
            if let Some(id) = args.first().and_then(Value::as_int) { lost.insert(id); }
        }
    }
    assert_eq!(lost, ids.iter().copied().collect());
    assert_eq!(f.call("entity", "CmdReturnBay", &commands).await.ok().unwrap(), Value::Dict(vec![]));
    returned(&f, &ids).await;
    let saved = infinity_storage::dao::items::dogma::overrides(&f.db, damaged).await.unwrap();
    let shield = saved.iter().find(|row| row.attribute_id == ATTR_SHIELD_CHARGE).unwrap();
    let armor = saved.iter().find(|row| row.attribute_id == ATTR_ARMOR_DAMAGE).unwrap();
    let hull = saved.iter().find(|row| row.attribute_id == ATTR_HULL_DAMAGE).unwrap();
    assert!(shield.value >= checkpoint.now[0] && shield.updated_at >= checkpoint.shield_at);
    assert!((armor.value - (checkpoint.stats.max[1] - checkpoint.now[1])).abs() < 1e-6);
    assert!((hull.value - (checkpoint.stats.max[2] - checkpoint.now[2])).abs() < 1e-6);
    }).await;
    f.cleanup().await;
    if let Err(panic) = result { std::panic::resume_unwind(panic); }
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with real SDE"]
async fn combat_drone_and_npc_death_share_real_effect_path() {
    let mut f = Fixture::new().await;
    let npc_source = infinity_storage::dao::map_telemetry::EventSource::NpcOccurrence as i16;
    let prior_occurrences: HashSet<i64> = f.db.query("SELECT source_id FROM game.map_events WHERE source=$1 AND solar_system_id=$2", &[&npc_source, &f.system]).await.unwrap().iter().map(|row| row.get("source_id")).collect();
    let mut unowned_drone = None;
    let result = catch_scenario(async {
    let ty = combat_type(&f);
    crate::services::drones::tests::fixture::train_drone(&f.db, &f.sde, &f.world, f.owner, ty).await;
    let drone = f.drone(ty, 1, true).await;
    for (item, attr, value) in [
        (f.ship, ATTR_DRONE_BANDWIDTH, 1_000_000.0),
        (f.ship, ATTR_MAX_TARGET_RANGE, 1_000_000.0),
        (f.ship, ATTR_SCAN_RESOLUTION, 1_000_000.0),
        (drone, ATTR_EM_DAMAGE, 1_000_000_000.0),
        (drone, ATTR_DAMAGE_MULTIPLIER, 1.0),
        (drone, ATTR_MAX_RANGE, 1_000_000.0),
        (drone, ATTR_TRACKING_SPEED, 1_000_000.0),
        (drone, ATTR_SHIELD_CAPACITY, 0.01),
        (drone, ATTR_ARMOR_HP, 0.01),
        (drone, ATTR_STRUCTURE_HP, 0.01),
        (drone, ATTR_SIGNATURE_RADIUS, 10000.0),
        (drone, ATTR_RATE_OF_FIRE, 100.0),
    ] { f.set(item, attr, value).await; }
    let npc_data = f.sde.types.iter().find(|t| t.category_id == Some(CATEGORY_ENTITY)
        && t.attribute(ATTR_ENTITY_KILL_BOUNTY).is_some_and(|v| v > 0.0)
        && [ATTR_EM_DAMAGE, ATTR_THERMAL_DAMAGE, ATTR_KINETIC_DAMAGE, ATTR_EXPLOSIVE_DAMAGE].iter().any(|attr| t.attribute(*attr).is_some_and(|v| v > 0.0))
        && t.attribute(ATTR_DAMAGE_MULTIPLIER).unwrap_or(1.0) > 0.0
        && t.attribute(ATTR_SCAN_RESOLUTION).is_some_and(|v| v > 0.0)
        && t.attribute(ATTR_STRUCTURE_HP).is_some_and(|v| v > 0.0)
        && t.group_id.and_then(|group| f.sde.wrecks.get(t.type_id, group, t.race_id.unwrap_or(0))).is_some())
        .expect("bounty-bearing NPC with wreck");
    let npc_type = npc_data.type_id;
    let wreck_type = f.sde.wrecks.get(npc_type, npc_data.group_id.unwrap(), npc_data.race_id.unwrap_or(0)).unwrap();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    f.world.register_pilot(f.owner, tx);
    let args = [Value::list([Value::tuple([Value::Int(drone), Value::Int(1)])]), Value::None, Value::Bool(false)];
    let Value::Dict(launched) = f.call("ship", "LaunchDrones", &args).await.ok().unwrap() else { panic!("launch mapping") };
    assert_eq!(launched[0].1, Value::list([Value::Int(drone)]));
    let npc = crate::services::combat::npc::spawn(&f.db, &f.world, f.system, f.sde.types.get(npc_type).unwrap(), 1, [1000.0, 0.0, 0.0], infinity_core::time::now_ms(), None).await.ok().unwrap();
    let kwargs = Value::None;
    let args = [Value::Int(npc)];
    let lock = Call { request: None, service: "dogmaIM", method: "AddTarget", args: &args, kwargs: &kwargs, bound: true, bind_params: None };
    crate::services::dogma::dispatch(&mut f.client, &lock).await.ok().unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(30), async {
        while !crate::services::combat::targeting_charges::targets_of(f.owner).contains(&npc) {
            assert!(f.world.after(f.system, 100).await);
        }
    }).await.expect("target lock");
    let balance = infinity_storage::dao::wallets::characters::balance(&f.db, f.owner).await.unwrap();
    let args = [Value::list([Value::Int(drone)]), Value::Int(npc)];
    assert_eq!(f.call("entity", "CmdEngage", &args).await.ok().unwrap(), Value::Dict(vec![]));
    tokio::time::timeout(std::time::Duration::from_secs(30), async {
        while f.world.ball(f.system, npc).await.is_some() { assert!(f.world.after(f.system, 100).await); }
    }).await.expect("drone NPC kill");
    tokio::time::timeout(std::time::Duration::from_secs(30), async {
        while f.db.query_opt("SELECT item_id FROM game.items WHERE owner_id=$1 AND location_id=$2 AND type_id=$3", &[&f.owner, &f.system, &wreck_type]).await.unwrap().is_none() {
            assert!(f.world.after(f.system, 100).await);
        }
    }).await.expect("NPC wreck");
    f.world.flush_positions().await.unwrap();
    let pools = crate::dao::npc_bounties::for_character(&f.db, f.owner).await.unwrap();
    let batch = pools.first().expect("drone kill bounty batch").batch;
    assert_eq!(infinity_storage::dao::wallets::characters::balance(&f.db, f.owner).await.unwrap(), balance);
    crate::services::bounty::npc::settle_due(&f.db, &f.world, (f.owner, batch.started_at), batch.due_at).await.unwrap();
    assert!(infinity_storage::dao::wallets::characters::balance(&f.db, f.owner).await.unwrap() > balance);
    let post_kill = infinity_storage::dao::wallets::characters::balance(&f.db, f.owner).await.unwrap();
    let neutral = f.drone(ty, 1, true).await;
    unowned_drone = Some(neutral);
    let args = [Value::list([Value::tuple([Value::Int(neutral), Value::Int(1)])]), Value::None, Value::Bool(false)];
    let Value::Dict(launched) = f.call("ship", "LaunchDrones", &args).await.ok().unwrap() else { panic!("launch mapping") };
    assert_eq!(launched[0].1, Value::list([Value::Int(neutral)]));
    f.call("entity", "CmdAbandonDrone", &[Value::list([Value::Int(neutral)])]).await.ok().unwrap();
    assert_eq!(f.db.query_one("SELECT owner_id FROM game.items WHERE item_id=$1", &[&neutral]).await.unwrap().get::<_, i64>("owner_id"), OWNER_UNOWNED);
    let (system, ship) = (f.system, f.ship);
    assert!(f.world.with(system, move |s| s.drone(neutral).is_some_and(|d| d.owner() == OWNER_UNOWNED && d.controller().is_none())).await.unwrap());
    let generation = crate::space::targeting::next_generation();
    let facts = f.world.with(system, move |s| s.prepare_combat_source(ship, None, None, None,
        infinity_service::facts::FactOrigin::Natural, generation, 1, 1, |_| true)).await.unwrap().unwrap();
    let outcome = damage::apply_damage_guarded(&f.db, &f.world, system, neutral, [1e30; 4],
        damage::DamageSource { facts: Some(facts), ..Default::default() }, false,
        move |s| s.drone(neutral).is_some_and(|d| d.owner() == OWNER_UNOWNED)).await.unwrap().unwrap();
    assert!(outcome.lethal);
    f.world.with(system, move |s| s.retire_combat_source(generation).unwrap()).await.unwrap();
    assert!(f.world.ball(system, neutral).await.is_none());
    assert!(f.db.query_opt("SELECT item_id FROM game.items WHERE item_id=$1", &[&neutral]).await.unwrap().is_none());
    assert!(f.db.query("SELECT 1 FROM game.repairable_recovery_groups WHERE source_item_id=$1 UNION ALL SELECT 1 FROM game.repairable_recovery_items WHERE item_id=$1",
        &[&neutral]).await.unwrap().is_empty());
    let before_items: i64 = f.db.query_one("SELECT count(*) FROM game.items WHERE owner_id=$1 AND location_id=$2", &[&f.owner, &f.system]).await.unwrap().get("count");
    let pos = f.world.ball(f.system, drone).await.unwrap().pos;
    let attacker = crate::services::combat::npc::spawn(&f.db, &f.world, f.system, f.sde.types.get(npc_type).unwrap(), 1, pos, infinity_core::time::now_ms(), Some(f.owner)).await.ok().unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(60), async {
        while f.world.ball(f.system, drone).await.is_some() {
            assert!(f.world.ball(f.system, attacker).await.is_some());
            assert!(f.world.after(f.system, 100).await);
        }
        while f.db.query_opt("SELECT group_id FROM game.repairable_recovery_groups WHERE source_item_id=$1", &[&drone]).await.unwrap().is_none() {
            assert!(f.world.after(f.system, 100).await);
        }
    }).await.expect("NPC brain destroys drone");
    let selection = recovery::list_owned(&f.db, f.owner).await.unwrap().into_iter().find(|s| s.group.shape.item.get() == drone).unwrap();
    assert_eq!((selection.group.kind, selection.group.beneficiary, selection.group.loss_id),
        (recovery::SourceKind::Drone, f.owner, None));
    assert_eq!(selection.items.len(), 1);
    let member = &selection.items[0];
    assert_eq!((member.item.get(), member.group, member.original_owner, member.type_id, member.flag, member.quantity, member.singleton),
        (drone, selection.group.id, f.owner, ty, 0, 1, true));
    let physical = custody::capture_many(&f.db, &[member.item]).await.unwrap().remove(0);
    assert_eq!((physical.owner, physical.location, physical.type_id, physical.flag, physical.quantity, physical.singleton, physical.brain_slot, physical.jump_clone),
        (NPC_CORP_INTERBUS, selection.group.id.get(), ty, 0, 1, true, None, None));
    assert_eq!(f.db.query_one("SELECT value FROM game.item_attributes WHERE item_id=$1 AND attribute_id=$2",
        &[&drone, &ATTR_EM_DAMAGE]).await.unwrap().get::<_, f64>("value"), 1_000_000_000.0);
    assert_eq!(infinity_storage::dao::wallets::characters::balance(&f.db, f.owner).await.unwrap(), post_kill);
    assert_eq!(f.db.query_one("SELECT count(*) FROM game.items WHERE owner_id=$1 AND location_id=$2", &[&f.owner, &f.system]).await.unwrap().get::<_, i64>("count"), before_items - 1);
    let mut death_state = false;
    let mut physical_source = false;
    while let Ok((event, args)) = rx.try_recv() {
        if event == "OnDamageMessage" {
            if let Some(Value::Dict(fields)) = args.first() {
                physical_source |= fields.iter().any(|(key, value)| *key == Value::str("source") && *value == Value::Int(attacker));
            }
        }
        if event == "OnDroneStateChange" && args.first().and_then(Value::as_int) == Some(drone)
            && args.get(1) == Some(&Value::None) && args.get(2) == Some(&Value::None) { death_state = true; }
    }
    assert!(death_state);
    assert!(physical_source);
    assert!(f.world.ball(f.system, f.ship).await.is_some());
    assert!(f.db.query("SELECT 1 FROM game.repairable_recovery_groups WHERE source_item_id=$1", &[&f.ship]).await.unwrap().is_empty());
    assert!(f.db.query("SELECT 1 FROM game.killmails WHERE victim_item_id=ANY($1) UNION ALL SELECT 1 FROM game.map_events WHERE source=$2 AND source_id=ANY($1)",
        &[&[drone, neutral].as_slice(), &(infinity_storage::dao::map_telemetry::EventSource::UnpilotedShip as i16)]).await.unwrap().is_empty());
    }).await;
    if let Some(id) = unowned_drone {
        f.world.remove_ball(f.system, id).await;
        crate::services::combat::forget_ship(id);
        f.db.execute("DELETE FROM game.item_attributes WHERE item_id=$1", &[&id]).await.unwrap();
        infinity_storage::dao::items::inventory::delete(&f.db, id).await.unwrap();
    }
    let occurrences: Vec<i64> = f.db.query("SELECT source_id FROM game.map_events WHERE source=$1 AND solar_system_id=$2", &[&npc_source, &f.system]).await.unwrap().iter().map(|row| row.get("source_id")).filter(|id| !prior_occurrences.contains(id)).collect();
    f.db.execute("DELETE FROM game.map_events WHERE source=$1 AND solar_system_id=$2 AND source_id=ANY($3)", &[&npc_source, &f.system, &occurrences]).await.unwrap();
    f.cleanup().await;
    if let Err(panic) = result { std::panic::resume_unwind(panic); }
}

/// Real launch and native destiny motion against a separately admitted,
/// stationary physical hull. No attribute, health, hit-roll or clock overrides.
#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with real SDE"]
async fn guard_stationary_target_settles_to_cruise_orbit() {
    use crate::space::{dist, MODE_ORBIT, MODE_STOP};
    let mut f = Fixture::with_hold_attributes(&[ATTR_DRONE_CAPACITY, ATTR_DRONE_BANDWIDTH]).await;
    let result = catch_scenario(async {
        let ty = f.sde.types.iter().filter(|t| t.published == Some(true)
            && t.category_id == Some(CATEGORY_DRONE)
            && t.attribute(ATTR_DRONE_BANDWIDTH_USED).is_some_and(|v| v > 0.0 && v <= 5.0)
            && t.attribute(ATTR_MAX_VELOCITY).is_some_and(|v| v > 3000.0)
            && t.effects().iter().any(|e| registry::resolve(&f.sde, e.effect_id).is_some_and(|e| e.kind == EffectKind::Turret)))
            .min_by_key(|t| t.type_id).expect("fast light combat drone").type_id;
        super::fixture::train_drone(&f.db, &f.sde, &f.world, f.owner, ty).await;
        let drone = f.drone(ty, 1, true).await;
        let args = [Value::list([Value::tuple([Value::Int(drone), Value::Int(1)])]), Value::None, Value::Bool(false)];
        assert_eq!(f.call("ship", "LaunchDrones", &args).await.ok().unwrap(),
            Value::Dict(vec![(Value::Int(drone), Value::list([Value::Int(drone)]))]));
        let ship = f.ship;
        let profile = f.world.with(f.system, move |s| {
            let d = s.drone(drone).unwrap();
            let controller = s.sampled_ball(ship).unwrap();
            (d.spec().clone(), s.ball(drone).unwrap().max_vel, controller.pos,
                (controller.corp_id, controller.alliance_id), controller.type_id)
        }).await.unwrap();
        let (spec, maximum, origin, affiliation, target_type) = profile;
        assert!(spec.cruise_speed > 0.0 && spec.cruise_speed < f64::from(maximum));
        assert!(spec.chase_distance > spec.orbit_range && spec.optimal_range > spec.orbit_range);
        assert_eq!(f.sde.types.get(target_type).unwrap().category_id, Some(CATEGORY_SHIP));
        let target_pos = [origin[0] + spec.optimal_range * 3.0, origin[1], origin[2]];
        let target = infinity_storage::dao::items::creation::positioned(
            &f.db, target_type, f.owner, f.system, target_pos).await.unwrap();
        let fit = Fit::for_space_type(f.sde.clone(), target_type, Vec::new());
        let victim = crate::services::space_balls::owned_child(&fit.dogma, Key::Ship, target,
            target_type, f.owner, affiliation, target_pos, [1.0; 3]).ok().unwrap();
        crate::services::effects::tests::fixture::admit(&f.db, &f.world, f.system, victim).await;
        crate::services::tests::fixture::bind_cold(&f.world, f.system, target_type, &[(f.owner, target)]).await;
        let owner = f.owner;
        let create = Call { request: None, service: "fleetObjectHandler", method: "CreateFleet", args: &[],
            kwargs: &Value::None, bound: false, bind_params: None };
        crate::services::fleets::dispatch(&mut f.client, &create).await.unwrap().ok().unwrap();
        let fleet = f.client.bound.values().find_map(|(service, param)|
            (service == "fleetObjectHandler").then(|| param.as_int()).flatten()).unwrap();
        let args = [Value::Int(i64::from(target_type)), Value::None, Value::None];
        let params = Value::Int(fleet);
        let init = Call { request: None, service: "fleetObjectHandler", method: "Init", args: &args,
            kwargs: &Value::None, bound: true, bind_params: Some(&params) };
        crate::services::fleets::dispatch(&mut f.client, &init).await.unwrap().ok().unwrap();
        assert!(crate::services::fleets::same_fleet(owner, owner));
        let generation = f.world.with(f.system, move |s| {
            let controller = s.sampled_ball(ship).unwrap();
            let victim = s.sampled_ball(target).unwrap();
            assert_eq!(victim.mode, MODE_STOP);
            assert!(victim.char_id.is_none());
            assert_eq!(s.pilot_ball(owner).unwrap().id, ship, "target admission must not replace the controller");
            assert!(s.combat_membership_generation(target).is_some(), "target requires real resident combat admission");
            assert!(dist(controller.pos, victim.pos) <= s.drone(drone).unwrap().spec().control_range,
                "initial target must be inside the real controller's control range");
            assert!(s.drone_order(drone, owner, ship, DroneOrder::Guard(owner)));
            s.drone_attack(target, ship);
            s.drone(drone).unwrap().order_generation()
        }).await.unwrap();
        let mut cruise_ticks = 0;
        let mut retunes = 0;
        let mut previous_fraction = None;
        // Bounded real actor seconds, not a fast-forwarded clock.
        tokio::time::timeout(std::time::Duration::from_secs(90), async {
            for _ in 0..60 {
                assert!(f.world.after(f.system, 1000).await);
                let (gap, fraction, mode, orbit, current_generation) = f.world.with(f.system, move |s| {
                    s.drone_attack(target, ship);
                    let me = s.sampled_ball(drone).unwrap();
                    let victim = s.sampled_ball(target).unwrap();
                    (dist(me.pos, victim.pos) - f64::from(me.radius) - f64::from(victim.radius),
                        me.speed_fraction, me.mode, me.follow_range,
                        s.drone(drone).unwrap().order_generation())
                }).await.unwrap();
                assert_eq!(current_generation, generation, "standing target must not restart its order");
                assert_eq!(mode, MODE_ORBIT);
                assert_eq!(orbit, spec.orbit_range as f32);
                if previous_fraction.is_some_and(|previous| previous != fraction) { retunes += 1; }
                previous_fraction = Some(fraction);
                if gap <= spec.optimal_range && fraction < 1.0 {
                    assert!((f64::from(fraction) - spec.cruise_speed / f64::from(maximum)).abs() < 1e-6);
                    cruise_ticks += 1;
                }
                if cruise_ticks >= 5 { break; }
            }
        }).await.expect("bounded native pursuit");
        assert!(cruise_ticks >= 5, "stationary target never reached cruise orbit");
        assert!(retunes <= 1, "standing target bounced between propulsion regimes");
        f.world.remove_ball(f.system, target).await;
    }).await;
    f.cleanup().await;
    if let Err(panic) = result { std::panic::resume_unwind(panic); }
}
