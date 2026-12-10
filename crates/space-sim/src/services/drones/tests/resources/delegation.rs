use std::future::Future;
use anyhow::{anyhow, ensure, Result};
use marshal::Value;
use infinity_core::{consts::{*, dogma::*}};
use crate::{services::{effects::{registry, EffectKind, JammingType, registry::{EffectAttribute, EffectFlag}}}, space::drone::DroneOrder}; use infinity_service::call::Call;
use super::{fleet::form_fleet, super::fixture::Fixture};

fn call_error(error: infinity_service::call::CallError) -> anyhow::Error {
    match error {
        infinity_service::call::CallError::Internal(error) => error,
        infinity_service::call::CallError::User { msg, dict } => anyhow!("UserError {msg}: {dict:?}"),
    }
}

async fn catch_scenario<F: Future<Output = Result<()>>>(future: F) -> std::thread::Result<Result<()>> {
    let mut future = std::pin::pin!(future);
    std::future::poll_fn(|cx| match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| future.as_mut().poll(cx))) {
        Ok(std::task::Poll::Ready(result)) => std::task::Poll::Ready(Ok(result)),
        Ok(std::task::Poll::Pending) => std::task::Poll::Pending,
        Err(panic) => std::task::Poll::Ready(Err(panic)),
    }).await
}

pub(in crate::services) async fn lock(f: &mut Fixture, owner: i64, target: i64) -> Result<()> {
    ensure!(f.client.session.int("charid") == Some(owner), "lock owner matches the actual client session");
    let ship = f.client.session.int("shipid").ok_or_else(|| anyhow!("locking session has no ship"))?;
    let (delay, diagnostic, tokens, origin) = f.world.with(f.system, move |actor| {
        let source = actor.sampled_ball(ship).expect("locking fixture ship");
        let victim = actor.sampled_ball(target).expect("locking fixture target");
        let (scan, range) = actor.with_combat_fit(ship, |fit, _, _|
            (fit.dogma.value(infinity_dogma::Key::Ship, ATTR_SCAN_RESOLUTION),
             fit.dogma.value(infinity_dogma::Key::Ship, ATTR_MAX_TARGET_RANGE))).expect("resident sensor fit");
        let signature = actor.sde().and_then(|sde| sde.types.get(victim.type_id))
            .and_then(|ty| ty.attribute(ATTR_SIGNATURE_RADIUS)).unwrap_or(f64::from(victim.radius));
        let delay = crate::space::lock_time_ms(scan, signature);
        let tokens = (actor.capture_ball(ship), actor.capture_ball(target));
        (delay, format!("ship_type={} target_type={} scan={scan} signature={signature} range={range} lock_ms={delay} source_pos={:?} target_pos={:?} cloaks={}/{}",
            source.type_id, victim.type_id, source.pos, victim.pos, source.cloak, victim.cloak), tokens, (source.pos, victim.pos))
    }).await.expect("locking fixture actor");
    eprintln!("real target-lock deadline: {diagnostic}");
    let wait = if delay <= 30_000 { std::time::Duration::from_secs(30) }
        else { std::time::Duration::from_millis(delay) + std::time::Duration::from_secs(30) };
    let args = [Value::Int(target)];
    let kwargs = Value::None;
    let call = Call { request: None, service: "dogmaIM", method: "AddTarget", args: &args, kwargs: &kwargs, bound: true, bind_params: None };
    let answer = crate::services::dogma::dispatch(&mut f.client, &call).await;
    eprintln!("actual AddTarget owner={owner} ship={ship} target={target} result={answer:?}");
    answer.map_err(call_error)?;
    let start = std::time::Instant::now();
    let result = tokio::time::timeout(wait, async {
        let checkpoints = [0, delay / 2, delay, delay.saturating_add(1_000), delay.saturating_add(5_000)];
        let mut next = 0;
        let mut previous = None;
        loop {
            let current = crate::services::combat::targeting_charges::tests::lock_attempt_state(owner, target);
            let changed = previous != Some(current);
            previous = Some(current);
            if changed || (next < checkpoints.len() && start.elapsed().as_millis() >= u128::from(checkpoints[next])) {
                let snapshot = f.world.with(f.system, move |actor|
                    crate::services::combat::targeting_charges::tests::lock_attempt_diagnostic(actor, owner, ship, target, tokens, origin)).await;
                eprintln!("lock checkpoint elapsed_ms={} state_changed={changed} {snapshot:?}", start.elapsed().as_millis());
                if next < checkpoints.len() && start.elapsed().as_millis() >= u128::from(checkpoints[next]) { next += 1; }
            }
            if crate::services::combat::targeting_charges::targets_of(owner).contains(&target) { break; }
            ensure!(f.world.after(f.system, 100).await, "system stopped during lock");
        }
        Ok::<_, anyhow::Error>(())
    }).await;
    if result.is_err() {
        let current = f.world.with(f.system, move |actor|
            crate::services::combat::targeting_charges::tests::lock_attempt_diagnostic(actor, owner, ship, target, tokens, origin)).await;
        return Err(anyhow!("target lock timed out after fitted sensor deadline: {diagnostic}; current={current:?}"));
    }
    result.map_err(|_| anyhow!("target lock deadline elapsed"))??;
    Ok(())
}

async fn launch(f: &mut Fixture, drone: i64) -> Result<()> {
    let args = [Value::list([Value::tuple([Value::Int(drone), Value::Int(1)])]), Value::None, Value::Bool(false)];
    let result = f.call("ship", "LaunchDrones", &args).await.map_err(call_error)?;
    ensure!(result == Value::Dict(vec![(Value::Int(drone), Value::list([Value::Int(drone)]))]), "launch refused: {result:?}");
    Ok(())
}

pub(in crate::services) async fn command(f: &mut Fixture, name: &str, args: &[Value]) -> Result<()> {
    let result = f.call("entity", name, args).await.map_err(call_error)?;
    ensure!(result == Value::Dict(vec![]), "{name} refused: {result:?}");
    Ok(())
}

pub(in crate::services) async fn delegated_target(f: &Fixture, drone: i64, order: DroneOrder, target: i64) -> Result<()> {
    tokio::time::timeout(std::time::Duration::from_secs(30), async {
        loop {
            let state = f.world.with(f.system, move |s| s.drone_snapshot(drone)).await.ok_or_else(|| anyhow!("system stopped"))?;
            if state.is_some_and(|d| d.record.order == order && d.record.target == Some(target)) { return Ok::<_, anyhow::Error>(()); }
            ensure!(f.world.after(f.system, 100).await, "system stopped waiting for delegated target");
        }
    }).await.map_err(|_| anyhow!("delegated target timed out"))?
}

pub(in crate::services) fn webifier(f: &Fixture) -> Result<(i32, registry::Effect, String)> {
    f.sde.types.iter().filter(|t| t.published == Some(true) && t.category_id == Some(CATEGORY_MODULE))
        .find_map(|t| t.effects().iter().filter_map(|e| registry::resolve(&f.sde, e.effect_id))
            .find(|e| e.kind == (EffectKind::Projected { jamming: JammingType::Webify }) && e.has(EffectFlag::Offensive))
            .and_then(|e| f.sde.dogma.effect(e.id as i32).and_then(|row| row.name.clone()).map(|name| (t.type_id, e, name))))
        .ok_or_else(|| anyhow!("no published offensive webifier"))
}

pub(in crate::services) async fn prepare_webifier(f: &Fixture, delegate: i64, delegate_ship: i64, web_type: i32, web_effect: &registry::Effect) -> Result<i64> {
    let module: i64 = f.db.query_one("INSERT INTO game.items (type_id,owner_id,location_id,flag_id,quantity,singleton,online) VALUES ($1,$2,$3,$4,1,true,true) RETURNING item_id", &[&web_type, &delegate, &delegate_ship, &FLAG_HI_SLOT_FIRST]).await?.get("item_id");
    f.set(delegate_ship, ATTR_MAX_TARGET_RANGE, 100_000.0).await;
    f.set(delegate_ship, ATTR_SCAN_RESOLUTION, 1_000_000.0).await;
    if let Some(attr) = web_effect.attribute(EffectAttribute::Range) { f.set(module, attr, 100_000.0).await; }
    let fit = crate::services::fit::Fit::load_in_space(&f.db, &f.world, f.system, delegate, delegate_ship).await.map_err(|e| anyhow!("delegate fit: {e:?}"))?;
    ensure!(crate::services::tests::fixture::publish_fitting(&f.world, f.system, delegate, delegate_ship, fit).await, "delegate fit publication failed");
    Ok(module)
}

pub(in crate::services) async fn activate_webifier(f: &mut Fixture, args: &[Value], kwargs: &Value) -> infinity_service::call::CallResult {
    let call = Call { request: None, service: "dogmaIM", method: "Activate", args, kwargs, bound: false, bind_params: None };
    crate::services::dogma::dispatch(&mut f.client, &call).await
}


#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with real SDE"]
async fn fleet_assist_and_guard_follow_admitted_nonweapon_attacks() -> Result<()> {
    let mut f = Fixture::new().await;
    let primary = (f.owner, f.ship);
    let mut secondary = Vec::new();
    let result = catch_scenario(async {
        let (delegate, delegate_ship) = f.add_pilot().await;
        secondary.push((delegate, delegate_ship));
        let (attacker, attacker_ship) = f.add_pilot().await;
        secondary.push((attacker, attacker_ship));
        for (character, ship, level) in [(delegate, delegate_ship, 2), (attacker, attacker_ship, 0), (primary.0, primary.1, 2)] {
            f.client.session.apply(vec![("charid", Value::Int(character)), ("shipid", Value::Int(ship))]);
            crate::services::dispatch(&mut f.client, &Call { request: None,
                service: "crimewatch", method: "SetSafetyLevel", args: &[Value::Int(level)],
                kwargs: &Value::Dict(Vec::new()), bound: true, bind_params: None,
            }).await.map_err(call_error)?;
        }
        let fleet = form_fleet(&mut f.client, f.system, f.owner, f.ship, delegate, delegate_ship).await?;
        ensure!(!crate::services::fleets::same_fleet(primary.0, attacker), "attacker unexpectedly in fleet");
        let (combat_type, combat_effect) = f.sde.types.iter().filter(|t| t.published == Some(true) && t.category_id == Some(CATEGORY_DRONE)
            && t.attribute(ATTR_DRONE_BANDWIDTH_USED).is_some_and(|v| v > 0.0))
            .find_map(|t| t.effects().iter().filter_map(|e| registry::resolve(&f.sde, e.effect_id))
                .find(|e| e.kind == EffectKind::Turret).map(|e| (t.type_id, e)))
            .ok_or_else(|| anyhow!("no published combat drone"))?;
        let (ecm_type, ecm_effect) = f.sde.types.iter().filter(|t| t.published == Some(true) && t.category_id == Some(CATEGORY_DRONE)
            && t.attribute(ATTR_DRONE_BANDWIDTH_USED).is_some_and(|v| v > 0.0)
            && !t.effects().iter().any(|e| registry::resolve(&f.sde, e.effect_id).is_some_and(|e| matches!(e.kind, EffectKind::Turret | EffectKind::Missile))))
            .find_map(|t| t.effects().iter().filter_map(|e| registry::resolve(&f.sde, e.effect_id))
                .find(|e| e.kind == EffectKind::Ecm && e.has(EffectFlag::Offensive)).map(|e| (t.type_id, e)))
            .ok_or_else(|| anyhow!("no published offensive ECM drone"))?;
        let (web_type, web_effect, web_name) = webifier(&f)?;
        crate::services::drones::tests::fixture::train_drone(&f.db, &f.sde, &f.world, f.owner, combat_type).await;
        let drone = f.drone(combat_type, 1, true).await;
        f.set(primary.1, ATTR_DRONE_BANDWIDTH, 1_000_000.0).await;
        f.set(drone, ATTR_SCAN_RESOLUTION, 1_000_000.0).await;
        f.set(drone, ATTR_MAX_RANGE, 100_000.0).await;
        f.set(drone, combat_effect.attribute(EffectAttribute::Duration).unwrap_or(ATTR_RATE_OF_FIRE), 500.0).await;
        launch(&mut f, drone).await?;
        command(&mut f, "CmdAssist", &[Value::Int(delegate), Value::list([Value::Int(drone)])]).await?;
        let module = prepare_webifier(&f, delegate, delegate_ship, web_type, &web_effect).await?;
        let npc_type = f.sde.types.iter().find(|t| t.category_id == Some(CATEGORY_ENTITY) && t.attribute(ATTR_STRUCTURE_HP).is_some_and(|v| v > 0.0))
            .ok_or_else(|| anyhow!("no NPC target"))?.type_id;
        let npc = crate::services::combat::npc::spawn(&f.db, &f.world, f.system, f.sde.types.get(npc_type).unwrap(), 1, [1000.0, 0.0, 0.0], infinity_core::time::now_ms(), None).await.map_err(call_error)?;
        let args = [Value::Int(module), Value::str(&web_name), Value::Int(npc), Value::Int(0)];
        let kwargs = Value::Dict(vec![]);
        f.client.session.apply(vec![("charid", Value::Int(delegate)), ("shipid", Value::Int(delegate_ship))]);
        ensure!(activate_webifier(&mut f, &args, &kwargs).await.is_err(), "unlocked web unexpectedly accepted");
        let current = f.world.with(f.system, move |s| s.drone_snapshot(drone)).await.flatten().ok_or_else(|| anyhow!("missing drone"))?;
        ensure!(current.record.order == DroneOrder::Assist(delegate) && current.record.target.is_none(), "refused web retargeted assist");
        lock(&mut f, delegate, npc).await?;
        activate_webifier(&mut f, &args, &kwargs).await.map_err(call_error)?;
        delegated_target(&f, drone, DroneOrder::Assist(delegate), npc).await?;
        crate::services::combat::reset(&f.client);
        f.client.session.apply(vec![("charid", Value::Int(primary.0)), ("shipid", Value::Int(primary.1))]);
        command(&mut f, "CmdGuard", &[Value::Int(delegate), Value::list([Value::Int(drone)])]).await?;
        f.owner = attacker; f.ship = attacker_ship;
        crate::services::drones::tests::fixture::train_drone(&f.db, &f.sde, &f.world, f.owner, ecm_type).await;
        let jammer = f.drone(ecm_type, 1, true).await;
        f.owner = primary.0; f.ship = primary.1;
        f.set(attacker_ship, ATTR_DRONE_BANDWIDTH, 1_000_000.0).await;
        f.set(attacker_ship, ATTR_MAX_TARGET_RANGE, 100_000.0).await;
        f.set(attacker_ship, ATTR_SCAN_RESOLUTION, 1_000_000.0).await;
        f.set(jammer, ATTR_SCAN_RESOLUTION, 1_000_000.0).await;
        f.set(jammer, ATTR_MAX_RANGE, 100_000.0).await;
        for attr in [ATTR_SHIELD_CAPACITY, ATTR_ARMOR_HP, ATTR_STRUCTURE_HP] { f.set(jammer, attr, 1_000_000_000.0).await; }
        if let Some(attr) = ecm_effect.attribute(EffectAttribute::Range) { f.set(jammer, attr, 100_000.0).await; }
        for name in ["scanGravimetricStrengthBonus", "scanLadarStrengthBonus", "scanMagnetometricStrengthBonus", "scanRadarStrengthBonus"] {
            let attr = f.sde.dogma.attributes_by_name(name).next().ok_or_else(|| anyhow!("missing ECM attribute {name}"))?.attribute_id;
            f.set(jammer, attr, 0.0).await;
        }
        f.client.session.apply(vec![("charid", Value::Int(attacker)), ("shipid", Value::Int(attacker_ship))]);
        launch(&mut f, jammer).await?;
        lock(&mut f, attacker, delegate_ship).await?;
        command(&mut f, "CmdEngage", &[Value::list([Value::Int(jammer)]), Value::Int(delegate_ship)]).await?;
        delegated_target(&f, drone, DroneOrder::Guard(delegate), jammer).await?;
        ensure!(!crate::services::combat::jamming::is_jammed(delegate_ship, infinity_core::time::now_ms()), "zero-strength ECM jammed delegate");
        crate::services::combat::reset(&f.client);
        f.client.session.apply(vec![("charid", Value::Int(delegate)), ("shipid", Value::Int(delegate_ship))]);
        let params = Value::Int(fleet); let kwargs = Value::None;
        let leave = Call { request: None, service: "fleetObjectHandler", method: "LeaveFleet", args: &[], kwargs: &kwargs, bound: true, bind_params: Some(&params) };
        crate::services::fleets::dispatch(&mut f.client, &leave).await.ok_or_else(|| anyhow!("missing LeaveFleet"))?.map_err(call_error)?;
        ensure!(!crate::services::fleets::same_fleet(primary.0, delegate), "delegate remained in fleet");
        let health = f.world.ball(f.system, jammer).await.ok_or_else(|| anyhow!("ECM drone missing after fleet departure"))?.health;
        f.client.session.apply(vec![("charid", Value::Int(primary.0)), ("shipid", Value::Int(primary.1))]);
        ensure!(f.world.after(f.system, 2000).await, "system stopped after fleet departure");
        let state = f.world.with(f.system, move |s| s.drone_snapshot(drone)).await.flatten().ok_or_else(|| anyhow!("missing guard drone"))?;
        let after = f.world.ball(f.system, jammer).await.ok_or_else(|| anyhow!("ECM drone missing after stale guard cycle"))?.health;
        ensure!(after == health, "guard damaged ECM drone after fleet departure");
        ensure!(state.record.order != DroneOrder::Guard(delegate) || state.record.target != Some(jammer), "guard remained active after fleet departure");
        Ok(())
    }).await;
    for (owner, ship) in secondary {
        f.client.session.apply(vec![("charid", Value::Int(owner)), ("shipid", Value::Int(ship))]);
        crate::services::combat::reset(&f.client);
    }
    f.owner = primary.0; f.ship = primary.1;
    f.client.session.apply(vec![("charid", Value::Int(primary.0)), ("shipid", Value::Int(primary.1))]);
    f.cleanup().await;
    match result { Ok(result) => result, Err(panic) => std::panic::resume_unwind(panic) }
}

#[cfg(feature = "tests-combat")]
#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with real SDE"]
async fn delegated_attack_uses_owner_safety_and_reports_to_owner() -> Result<()> {
    use crate::services::crimewatch::control::{self, SafetyLevel};
    let mut f = Fixture::low_security_system().await;
    let primary = (f.owner, f.ship);
    let result = catch_scenario(async {
        let (delegate, delegate_ship) = f.add_pilot().await;
        let (victim, victim_ship) = f.add_pilot().await;
        let position = [crate::services::tests::fixture::space_arena_x(&f.sde, f.system), 0.0, 0.0];
        let ships = [primary.1, delegate_ship, victim_ship];
        ensure!(f.db.execute("UPDATE game.items SET x=$2,y=$3,z=$4 WHERE item_id=ANY($1)",
            &[&ships.as_slice(), &position[0], &position[1], &position[2]]).await? == 3, "fixture ship placement");
        let (placed, placement) = tokio::sync::oneshot::channel();
        f.world.with(f.system, move |system| {
            for ship in ships {
                system.set_ball_position(ship, position, |_, _| true);
            }
            system.queue_destiny_flush(placed);
        }).await.ok_or_else(|| anyhow!("system stopped during fixture placement"))?;
        placement.await.map_err(|_| anyhow!("fixture placement was not applied"))?;
        form_fleet(&mut f.client, f.system, primary.0, primary.1, delegate, delegate_ship).await?;
        let (drone_type, drone_effect) = f.sde.types.iter().filter(|t| t.published == Some(true) && t.category_id == Some(CATEGORY_DRONE)
            && t.attribute(ATTR_DRONE_BANDWIDTH_USED).is_some_and(|v| v > 0.0))
            .find_map(|t| t.effects().iter().filter_map(|e| registry::resolve(&f.sde, e.effect_id))
                .find(|e| e.kind == EffectKind::Turret).map(|e| (t.type_id, e)))
            .ok_or_else(|| anyhow!("no combat drone"))?;
        let (web_type, web_effect, web_name) = f.sde.types.iter().filter(|t| t.published == Some(true) && t.category_id == Some(CATEGORY_MODULE))
            .find_map(|t| t.effects().iter().filter_map(|e| registry::resolve(&f.sde, e.effect_id))
                .find(|e| e.kind == (EffectKind::Projected { jamming: JammingType::Webify }) && e.has(EffectFlag::Offensive))
                .and_then(|e| f.sde.dogma.effect(e.id as i32).and_then(|row| row.name.clone()).map(|name| (t.type_id, e, name))))
            .ok_or_else(|| anyhow!("no webifier"))?;
        crate::services::drones::tests::fixture::train_drone(&f.db, &f.sde, &f.world, f.owner, drone_type).await;
        let drone = f.drone(drone_type, 1, true).await;
        for (item, attr, value) in [(primary.1, ATTR_DRONE_BANDWIDTH, 1_000_000.0), (drone, ATTR_SCAN_RESOLUTION, 1_000_000.0),
            (drone, ATTR_MAX_RANGE, 100_000.0), (drone, ATTR_EM_DAMAGE, 100.0), (drone, ATTR_DAMAGE_MULTIPLIER, 1.0),
            (delegate_ship, ATTR_MAX_TARGET_RANGE, 100_000.0), (delegate_ship, ATTR_SCAN_RESOLUTION, 1_000_000.0)] {
            f.set(item, attr, value).await;
        }
        f.set(drone, drone_effect.attribute(EffectAttribute::Duration).unwrap_or(ATTR_RATE_OF_FIRE), 2_000.0).await;
        launch(&mut f, drone).await?;
        let module: i64 = f.db.query_one("INSERT INTO game.items (type_id,owner_id,location_id,flag_id,quantity,singleton,online) VALUES ($1,$2,$3,$4,1,true,true) RETURNING item_id",
            &[&web_type, &delegate, &delegate_ship, &FLAG_HI_SLOT_FIRST]).await?.get("item_id");
        if let Some(attr) = web_effect.attribute(EffectAttribute::Range) { f.set(module, attr, 100_000.0).await; }
        let fit = crate::services::fit::Fit::load_in_space(&f.db, &f.world, f.system, delegate, delegate_ship).await.map_err(|e| anyhow!("delegate fit: {e:?}"))?;
        ensure!(crate::services::tests::fixture::publish_fitting(&f.world, f.system, delegate, delegate_ship, fit).await, "delegate fit publication");
        let (owner_tx, mut owner_rx) = tokio::sync::mpsc::unbounded_channel();
        let (delegate_tx, mut delegate_rx) = tokio::sync::mpsc::unbounded_channel();
        f.world.register_pilot(primary.0, owner_tx);
        f.world.register_pilot(delegate, delegate_tx);
        control::set_safety(&f.db, &f.world, primary.0, SafetyLevel::Full).await.map_err(call_error)?;
        control::set_safety(&f.db, &f.world, delegate, SafetyLevel::None).await.map_err(call_error)?;
        command(&mut f, "CmdAssist", &[Value::Int(delegate), Value::list([Value::Int(drone)])]).await?;
        f.client.session.apply(vec![("charid", Value::Int(delegate)), ("shipid", Value::Int(delegate_ship))]);
        lock(&mut f, delegate, victim_ship).await?;
        let before = f.world.ball(f.system, victim_ship).await.ok_or_else(|| anyhow!("victim absent"))?.health;
        let args = [Value::Int(module), Value::str(&web_name), Value::Int(victim_ship), Value::Int(1)];
        let kwargs = Value::Dict(vec![]);
        let call = Call { request: None, service: "dogmaIM", method: "Activate", args: &args, kwargs: &kwargs, bound: false, bind_params: None };
        crate::services::dogma::dispatch(&mut f.client, &call).await.map_err(call_error)?;
        let refusal = Value::dict([("notify", Value::unicode(infinity_core::messages::crimewatch::SAFETY_PREVENTS_ACTION))]);
        let (mut owner_refused, mut engaged) = (false, false);
        let notice = tokio::time::timeout(std::time::Duration::from_secs(30), async {
            while !owner_refused || !engaged {
                tokio::select! {
                    message = owner_rx.recv() => {
                        let (event, args) = message.ok_or_else(|| anyhow!("owner channel closed"))?;
                        if event == "OnRemoteMessage" && args.get(1) == Some(&refusal) {
                            owner_refused = true;
                        }
                    }
                    message = delegate_rx.recv() => {
                        let (event, args) = message.ok_or_else(|| anyhow!("delegate channel closed"))?;
                        ensure!(event != "OnRemoteMessage" || args.get(1) != Some(&refusal), "delegate received owner's refusal");
                        if event == "OnCrimewatchEngagementCreated" && args.first() == Some(&Value::Int(victim)) {
                            engaged = true;
                        }
                    }
                }
            }
            Ok::<(), anyhow::Error>(())
        }).await;
        notice.map_err(|_| anyhow!("owner refusal or delegate engagement timed out: owner_refused={owner_refused}, engaged={engaged}"))??;
        ensure!(f.world.ball(f.system, victim_ship).await.unwrap().health == before, "refused drone damaged target");
        ensure!(crate::services::crimewatch::weapons_timer(primary.0).is_none(), "refused drone applied owner aggression");
        while let Ok((event, args)) = delegate_rx.try_recv() {
            ensure!(event != "OnRemoteMessage" || args.get(1) != Some(&refusal), "delegate received owner's refusal");
        }
        tokio::time::timeout(std::time::Duration::from_secs(30), async {
            crate::services::combat::reset(&f.client);
            while crate::services::combat::state().active.contains_key(&module) {
                ensure!(f.world.after(f.system, 100).await, "system stopped during module shutdown");
            }
            control::set_safety(&f.db, &f.world, primary.0, SafetyLevel::None).await.map_err(call_error)?;
            control::set_safety(&f.db, &f.world, delegate, SafetyLevel::Full).await.map_err(call_error)?;
            f.client.session.apply(vec![("charid", Value::Int(primary.0)), ("shipid", Value::Int(primary.1))]);
            command(&mut f, "CmdAssist", &[Value::Int(delegate), Value::list([Value::Int(drone)])]).await?;
            f.client.session.apply(vec![("charid", Value::Int(delegate)), ("shipid", Value::Int(delegate_ship))]);
            lock(&mut f, delegate, victim_ship).await?;
            crate::services::dogma::dispatch(&mut f.client, &call).await.map_err(call_error)?;
            loop {
                let health = f.world.ball(f.system, victim_ship).await.ok_or_else(|| anyhow!("victim absent"))?.health;
                if health[0] < before[0] { return Ok::<(), anyhow::Error>(()); }
                ensure!(f.world.after(f.system, 100).await, "system stopped");
            }
        }).await.map_err(|_| anyhow!("accepted owner drone attack timed out"))??;
        Ok(())
    }).await;
    f.client.session.apply(vec![("charid", Value::Int(primary.0)), ("shipid", Value::Int(primary.1))]);
    f.cleanup().await;
    match result { Ok(result) => result, Err(panic) => std::panic::resume_unwind(panic) }
}
