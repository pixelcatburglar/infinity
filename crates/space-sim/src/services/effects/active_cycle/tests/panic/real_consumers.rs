//! Real drone launch and combat observations for the PANIC receiver scenario.
use marshal::Value;
use infinity_service::call::Call;
use infinity_core::consts::GROUP_SOLAR_SYSTEM;
mod docking;
mod actions;
mod flat;
mod missiles;
mod tests;

async fn outer_rock(world: &crate::space::World, system: i64, rocks: Vec<i64>) -> (i64, [f64; 3]) {
    world.with(system, move |actor| {
        let now = actor.now_ms();
        rocks.iter().filter_map(|&id| actor.ball(id).map(|ball| (id, ball.position_at(now), ball.radius)))
            .max_by(|a, b| (a.1[0] + f64::from(a.2)).total_cmp(&(b.1[0] + f64::from(b.2))))
    }).await.expect("actor").map(|(id, mut pos, radius)| {
        pos[0] += f64::from(radius) + 3_000.0;
        (id, pos)
    }).expect("source ore")
}

fn clear_pose(actor: &crate::space::System, point: [f64; 3], radius: f64, excluded: &[i64]) -> bool {
    actor.balls().filter(|ball| ball.massive && ball.cloak == 0 && ball.mode != crate::space::MODE_MISSILE
        && !excluded.contains(&ball.id))
        .all(|ball| crate::space::dist(point, ball.position_at(actor.now_ms())) > radius + f64::from(ball.radius))
}

fn required_skills_for(sde: &infinity_sde::Sde, types: &[i32]) -> Vec<(i32, i32)> {
    types.iter().copied().flat_map(|ty| infinity_social::skills::requirements::requirements(sde, ty))
        .fold(std::collections::BTreeMap::new(), |mut skills, (skill, level)| {
            skills.entry(skill).and_modify(|current: &mut i32| *current = (*current).max(level)).or_insert(level);
            skills
        }).into_iter().collect()
}

fn ordinary_drone(sde: &std::sync::Arc<infinity_sde::Sde>, hull: i32) -> Option<i32> {
    use crate::services::effects::{EffectKind, parameters::SourceInputs, registry};
    use crate::services::fit::{Fit};
    use infinity_dogma::Key;
    use infinity_core::consts::{CATEGORY_DRONE, dogma::{ATTR_DRONE_BANDWIDTH, ATTR_DRONE_BANDWIDTH_USED, ATTR_DRONE_CAPACITY}};
    let data = sde.types.get(hull)?;
    let capacity = data.attribute(ATTR_DRONE_CAPACITY)?;
    let bandwidth = data.attribute(ATTR_DRONE_BANDWIDTH)?;
    sde.types.iter().find(|drone| {
        if drone.published != Some(true) || drone.category_id != Some(CATEGORY_DRONE) { return false; }
        let Some(volume) = drone.volume else { return false };
        let Some(used) = drone.attribute(ATTR_DRONE_BANDWIDTH_USED) else { return false };
        if !(volume > 0.0 && volume * 2.0 <= capacity && used > 0.0 && used * 2.0 <= bandwidth) { return false; }
        let fit = Fit::for_space_type(sde.clone(), drone.type_id, Vec::new());
        let Ok(spec) = crate::services::drones::worker::spec(&fit.dogma, Key::Ship, drone.type_id) else { return false };
        let Some(effect) = spec.effect_id.and_then(|id| registry::resolve(sde, id)) else { return false };
        if effect.kind != EffectKind::Turret { return false; }
        matches!(crate::services::effects::parameters::capture_source(&fit, Key::Ship, &effect, spec.duration_ms),
            Ok(SourceInputs::Turret(inputs)) if inputs.raw.iter().any(|value| value.is_finite() && *value > 0.0))
    }).map(|drone| drone.type_id)
}

struct Receiver {
    client: crate::client::Client,
    _peer: tokio::net::TcpStream,
    rx: tokio::sync::mpsc::UnboundedReceiver<(String, Vec<Value>)>,
    system: i64,
    owner: i64,
    ship: i64,
    drone: i64,
    reserve_drone: i64,
    module: Option<i64>,
    cargo: Vec<i64>,
}

async fn receiver_hull(scene: &mut super::fixture::Scene, source_index: usize, db: &crate::db::Db, sde: &std::sync::Arc<infinity_sde::Sde>, hull: i32, drone_type: i32, module: Option<(i32, i32, &[(i32, f64)])>, cargo: &[i32], native_ball: bool) -> Receiver {
    use crate::services::tests::fixture::{create_ship, ShipItemSpec, ShipLocation};
    use infinity_core::consts::FLAG_DRONE_BAY;
    let world = scene.world().expect("source world");
    let system = scene.system().expect("source system");
    let (source, cfg) = { let space = scene.at(source_index); (space.fixture.ship, space.client.cfg.clone()) };
    let pos = world.ball(system, source).await.expect("source ball").pos;
    let spec = ShipItemSpec { type_id: drone_type, flag_id: FLAG_DRONE_BAY, quantity: 1, singleton: true, online: false, attributes: &[] };
    let mut specs = vec![spec, spec];
    if let Some((type_id, flag_id, attributes)) = module {
        specs.push(ShipItemSpec { type_id, flag_id, quantity: 1, singleton: true, online: true, attributes });
    }
    for &type_id in cargo {
        specs.push(ShipItemSpec { type_id, flag_id: infinity_core::consts::FLAG_CARGO, quantity: 1, singleton: false, online: false, attributes: &[] });
    }
    let fixture = create_ship(db, hull, ShipLocation::Space { system }, &specs).await.expect("receiver fixture");
    let (account, owner, ship, drone, reserve_drone) = (fixture.account, fixture.character, fixture.ship, fixture.items[0], fixture.items[1]);
    let cargo_start = 2 + usize::from(module.is_some());
    let cargo = fixture.items[cargo_start..].to_vec();
    let module = module.map(|_| fixture.items[2]);
    scene.adopt_receiver(fixture);
    let login = crate::handshake::Login { user_id: account, user_name: "test".into(), role: 0, client_id: 1, session_id: 1, language_id: "EN".into() };
    let (_listener, peer, mut client) = crate::services::tests::connected_client(db.clone(), sde.clone(), world.clone(), cfg, login).await;
    client.session.apply(vec![("userid", Value::Int(account)), ("role", Value::Int(0)), ("corpid", Value::Int(1)),
        ("charid", Value::Int(owner)), ("shipid", Value::Int(ship)), ("solarsystemid", Value::Int(system)), ("solarsystemid2", Value::Int(system))]);
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    client.notify_tx = tx.clone();
    world.register_pilot(owner, tx);
    world.set_online_session(owner, infinity_core::session::OnlineSession::from_session(&client.session));
    if native_ball {
        let row = infinity_storage::dao::items::space_ships::FreeShip { item_id: ship, type_id: hull, owner_id: owner, corporation_id: 1, alliance_id: -1, pos };
        let prepared = crate::services::ship::balls::piloted(db, sde.clone(), &row, owner, 0.0).await.expect("prepare pilot ship");
        world.system(system).await.expect("load system");
        world.with(system, move |actor| prepared.install(actor, |actor, ball| actor.add_ship(ball))).await.expect("install prepared ship");
    } else {
        let mut ball = crate::services::effects::tests::fixture::ball(ship, hull, owner, Some(owner), pos[0]);
        ball.pos = pos;
        ball.old_pos = pos;
        crate::services::effects::tests::fixture::admit(db, &world, system, ball).await;
    }
    assert_eq!(world.ball(system, ship).await.expect("receiver ball").type_id, hull, "native receiver hull");
    Receiver { client, _peer: peer, rx, system, owner, ship, drone, reserve_drone, module, cargo }
}

async fn launch(space: &mut Receiver, drone: i64) {
    let args = [Value::list([Value::tuple([Value::Int(drone), Value::Int(1)])]), Value::None, Value::Bool(false)];
    let kwargs = Value::None;
    let params = Value::tuple([Value::Int(space.system), Value::Int(GROUP_SOLAR_SYSTEM)]);
    let call = Call { request: None, service: "ship", method: "LaunchDrones", args: &args, kwargs: &kwargs, bound: true, bind_params: Some(&params) };
    let result = crate::services::ship::dispatch(&mut space.client, &call).await.expect("ship dispatch").expect("drone launch");
    assert_eq!(result, Value::Dict(vec![(Value::Int(drone), Value::list([Value::Int(drone)]))]), "original singleton launched");
}

async fn engage(space: &mut Receiver, drone: i64, target: i64) {
    missiles::lock(space, target).await;
    let args = [Value::list([Value::Int(drone)]), Value::Int(target)];
    let kwargs = Value::None;
    let params = Value::Int(space.system);
    let call = Call { request: None, service: "entity", method: "CmdEngage", args: &args, kwargs: &kwargs, bound: true, bind_params: Some(&params) };
    let result = crate::services::drones::dispatch(&mut space.client, &call).await.expect("entity dispatch").expect("engage");
    assert_eq!(result, Value::Dict(vec![]), "drone engage accepted");
}

async fn return_home(space: &mut Receiver, drone: i64) {
    let args = [Value::list([Value::Int(drone)])];
    let kwargs = Value::None;
    let params = Value::Int(space.system);
    let call = Call { request: None, service: "entity", method: "CmdReturnHome", args: &args, kwargs: &kwargs, bound: true, bind_params: Some(&params) };
    assert_eq!(crate::services::drones::dispatch(&mut space.client, &call).await.expect("entity dispatch").expect("return home"), Value::Dict(vec![]));
}

async fn target_health(space: &Receiver, target: i64) -> (f64, f64, f64) {
    space.client.world.with(space.system, move |system| system.ship_condition(target)).await.expect("actor").expect("target health")
}

async fn wait_drone_report(space: &mut Receiver, drone: i64, weapon: i32, positive: bool, phase: &'static str) -> f64 {
    let mut last_event = None;
    let mut last_unmatched_damage = None;
    let mut last_matching_damage = None;
    let mut damage_events = 0usize;
    let mut matching_events = 0usize;
    for _ in 0..300 {
        for (event, args) in super::drain(&mut space.rx) {
            last_event = Some(event);
            if last_event.as_deref() != Some("OnDamageMessage") { continue; }
            damage_events += 1;
            let [payload] = args.as_slice() else { panic!("damage message shape") };
            if infinity_service::values::value_field(payload, "source") != Some(&Value::Int(drone)) {
                last_unmatched_damage = Some(args);
                continue;
            }
            assert_eq!(infinity_service::values::value_field(payload, "weapon"), Some(&Value::Int(i64::from(weapon))), "drone weapon");
            assert!(infinity_service::values::value_field(payload, "hitQuality").and_then(Value::as_int).is_some(), "resolved hit quality");
            let damage = infinity_service::values::value_field(payload, "damage").and_then(Value::as_float).expect("resolved damage");
            matching_events += 1;
            if !positive || damage > 0.0 { return damage; }
            last_matching_damage = Some(args);
        }
        assert!(space.client.world.after(space.system, 100).await, "actor stopped during drone attack");
    }
    let victim = space.ship;
    let snapshot = tokio::time::timeout(std::time::Duration::from_secs(10), space.client.world.with(space.system, move |actor| {
        let record = actor.drone(drone);
        let ball = |id| actor.sampled_ball(id).map(|b| (b.id, b.pos, b.radius, b.mode, b.cloak, b.char_id));
        let drone_ball = ball(drone);
        let controller_ball = record.as_ref().and_then(|d| d.controller()).and_then(ball);
        let victim_ball = ball(victim);
        let drone_distance = drone_ball.as_ref().zip(victim_ball.as_ref())
            .map(|(d, v)| crate::space::dist(d.1, v.1));
        let controller_distance = controller_ball.as_ref().zip(victim_ball.as_ref())
            .map(|(c, v)| crate::space::dist(c.1, v.1));
        let surface_gap = drone_distance.zip(drone_ball.as_ref().zip(victim_ball.as_ref()))
            .map(|(distance, (d, v))| distance - f64::from(d.2) - f64::from(v.2));
        let valid = record.as_ref().map(|d| actor.drone_valid(drone, victim, d.order_generation()));
        let fields = record.as_ref().map(|d| (
            (d.order(), d.state(), d.target(), d.pending().is_some(), d.owner(), d.controller(), d.controller_owner(), d.order_generation()),
            (d.spec().control_range, d.spec().max_target_range, d.spec().optimal_range, d.spec().scan_resolution, d.spec().duration_ms),
        ));
        format!("record={fields:?} valid={valid:?} drone_ball={drone_ball:?} controller_ball={controller_ball:?} victim_ball={victim_ball:?} drone_distance={drone_distance:?} controller_distance={controller_distance:?} surface_gap={surface_gap:?}")
    })).await;
    panic!("drone produced no resolved damage report: phase={phase} victim={} ship={} drone={drone} weapon={weapon} positive={positive} damage_events={damage_events} matching_events={matching_events} last_event={last_event:?} last_unmatched_damage={last_unmatched_damage:?} last_matching_damage={last_matching_damage:?} snapshot={snapshot:?}", space.owner, space.ship);
}

async fn wait_zero_hit(space: &mut Receiver, drone: i64, weapon: i32, phase: &'static str, hull: i32, receiver_owner: i64, receiver_ship: i64, observed_expiry_ms: Option<i64>) {
    let miss = crate::services::effects::weapons::hit_quality(0.0);
    let mut last_observed_health_change = None;
    for _ in 0..300 {
        let mut hit = false;
        for (event, args) in super::drain(&mut space.rx) {
            if event == "OnModuleAttributeChanges" {
                if let Some(change) = health_change(&args, space.owner, space.ship) { last_observed_health_change = Some(change); }
                continue;
            }
            if event != "OnDamageMessage" { continue; }
            let [payload] = args.as_slice() else { panic!("damage message shape") };
            if infinity_service::values::value_field(payload, "source") != Some(&Value::Int(drone)) { continue; }
            if infinity_service::values::value_field(payload, "weapon") != Some(&Value::Int(i64::from(weapon))) { continue; }
            let quality = infinity_service::values::value_field(payload, "hitQuality").and_then(Value::as_int).expect("resolved hit quality");
            let damage = infinity_service::values::value_field(payload, "damage").and_then(Value::as_float).expect("resolved damage");
            assert_eq!(damage, 0.0, "no positive damage in observed panic prefix: phase={phase} hull={hull} receiver_owner={receiver_owner} receiver_ship={receiver_ship} victim_owner={} victim_ship={} drone={drone} weapon={weapon} quality={quality} consumed_at={} observed_expiry_ms={observed_expiry_ms:?} last_observed_health_change={last_observed_health_change:?} payload={payload:?}; report generation/capture time not retained", space.owner, space.ship, infinity_core::time::filetime_now());
            assert!(quality >= miss, "valid hit quality");
            hit |= quality > miss;
        }
        if hit { return; }
        assert!(space.client.world.after(space.system, 100).await, "actor stopped during drone attack");
    }
    panic!("drone produced no non-miss panic hit");
}

async fn capture_drone(space: &Receiver, drone: i64) -> crate::services::effects::parameters::SourceInputs {
    let world = space.client.world.clone();
    let system = space.system;
    let effect_id = world.with(system, move |actor| actor.drone(drone).expect("drone").spec().effect_id.expect("drone effect")).await.expect("actor");
    let effect = crate::services::effects::registry::resolve(&space.client.sde, effect_id).expect("drone effect metadata");
    world.with(system, move |actor| actor.with_combat_fit(drone, |fit, key, _| crate::services::effects::parameters::capture_source(fit, key, &effect, 0.0)))
        .await.expect("actor").expect("resident drone fit").expect("drone source inputs")
}

async fn movement(space: &Receiver) -> (f64, f64, f64) {
    use infinity_core::consts::dogma::{ATTR_MASS, ATTR_MAX_VELOCITY, ATTR_SCAN_RESOLUTION};
    let ship = space.ship;
    space.client.world.with(space.system, move |actor| {
        let ball = actor.ball(ship).expect("receiver ball");
        let native = (ball.mass, f64::from(ball.max_vel));
        let values = actor.resident_fit(ship, |fit, _| (
            fit.dogma.value(infinity_dogma::Key::Ship, ATTR_SCAN_RESOLUTION),
            fit.dogma.value(infinity_dogma::Key::Ship, ATTR_MASS),
            fit.dogma.value(infinity_dogma::Key::Ship, ATTR_MAX_VELOCITY),
        )).expect("receiver fit");
        assert!((native.0 - values.1).abs() <= values.1.abs() * 0.001, "native mass follows fitted mass");
        assert!((native.1 - values.2).abs() <= values.2.abs() * 0.001 + 0.01, "native speed follows fitted speed");
        values
    }).await.expect("actor")
}

async fn wait_movement(space: &Receiver, rx: &mut tokio::sync::mpsc::UnboundedReceiver<crate::space::SceneDelivery>, expected: (f64, f64, f64)) {
    use infinity_core::consts::dogma::{ATTR_MASS, ATTR_MAX_VELOCITY, ATTR_SCAN_RESOLUTION};
    let ship = space.ship;
    let mut published = false;
    for _ in 0..100 {
        while let Ok(delivery) = rx.try_recv() {
            match delivery {
                delivery @ crate::space::SceneDelivery::Destiny(_) => {
                    for event in crate::space::system::tests::events::destiny(delivery) {
                        published |= super::native_speed_matches(&event, ship, expected.2);
                    }
                }
                crate::space::SceneDelivery::Notify { event: "OnFleetStateChange", args } => {
                    assert!(matches!(args.as_slice(), [snapshot] if matches!(infinity_service::values::value_field(snapshot, "targetTags"), Some(Value::Dict(_)))), "fleet snapshot carries target tags");
                }
                crate::space::SceneDelivery::Notify { event, .. } => panic!("unexpected scene notify {event}"),
            }
        }
        let values = space.client.world.with(space.system, move |actor| {
            let ball = actor.ball(ship).expect("receiver ball");
            let native = (ball.mass, f64::from(ball.max_vel));
            let fit = actor.resident_fit(ship, |fit, _| (
                fit.dogma.value(infinity_dogma::Key::Ship, ATTR_SCAN_RESOLUTION),
                fit.dogma.value(infinity_dogma::Key::Ship, ATTR_MASS),
                fit.dogma.value(infinity_dogma::Key::Ship, ATTR_MAX_VELOCITY),
            )).expect("receiver fit");
            (native, fit)
        }).await.expect("actor");
        let near = |actual: f64, wanted: f64| (actual - wanted).abs() <= wanted.abs() * 0.001 + 0.01;
        if published && near(values.0.0, expected.1) && near(values.0.1, expected.2)
            && near(values.1.0, expected.0) && near(values.1.1, expected.1) && near(values.1.2, expected.2) { return; }
        assert!(space.client.world.after(space.system, 100).await, "actor stopped during movement publication");
    }
    panic!("native movement did not publish expected values");
}

async fn timed_lock(space: &mut Receiver, target: i64, scan: f64) {
    let ball = space.client.world.ball(space.system, target).await.expect("lock target");
    let signature = space.client.sde.types.get(ball.type_id)
        .and_then(|data| data.attribute(infinity_core::consts::dogma::ATTR_SIGNATURE_RADIUS))
        .unwrap_or(f64::from(ball.radius));
    let delay = i64::try_from(crate::space::lock_time_ms(scan, signature)).expect("lock delay");
    assert!(delay >= 500, "native lock leaves an observable pending interval");
    let owner = space.owner;
    let world = space.client.world.clone();
    let system = space.system;
    assert!(!crate::services::combat::targeting_charges::targets_of(owner).contains(&target), "target starts unlocked");
    let start = world.with(system, |actor| actor.now_ms()).await.expect("actor");
    let response = crate::services::effects::tests::fixture::dogma_call(&mut space.client, "AddTarget", &[Value::Int(target)]).await.expect("lock admission");
    let Value::Tuple(words) = response else { panic!("lock response tuple") };
    assert_eq!(words.len(), 2, "lock response arity");
    assert_eq!(words.first(), Some(&Value::Bool(true)), "native target lock pending");
    let admitted = world.with(system, |actor| actor.now_ms()).await.expect("actor");
    assert!(admitted < start.saturating_add(delay / 2), "lock admitted within pending window");
    let mut seen_pending = false;
    for _ in 0..(delay / 100 + 20) {
        let (now, completed) = world.with(system, move |actor| (
            actor.now_ms(), crate::services::combat::targeting_charges::targets_of(owner).contains(&target),
        )).await.expect("actor");
        if completed {
            assert!(seen_pending && now >= start.saturating_add(delay), "native completion follows pending scan delay");
            crate::services::effects::tests::fixture::dogma_call(&mut space.client, "RemoveTarget", &[Value::Int(target)]).await.expect("remove lock");
            assert!(!crate::services::combat::targeting_charges::targets_of(owner).contains(&target), "temporary lock removed");
            return;
        }
        seen_pending = true;
        assert!(world.after(system, 100).await, "actor stopped during scan lock");
    }
    panic!("native scan lock did not complete");
}

async fn positive_damage(victim: &mut Receiver, drone: i64, weapon: i32, before: (f64, f64, f64), phase: &'static str) {
    let damage = wait_drone_report(victim, drone, weapon, true, phase).await;
    let after = target_health(victim, victim.ship).await;
    assert!(damage > 0.0 && (after.0 < before.0 || after.1 > before.1 || after.2 > before.2), "drone dealt positive health damage");
}

async fn shield_stats(space: &Receiver) -> crate::services::combat::groups_health::ShipStats {
    let ship = space.ship;
    space.client.world.with(space.system, move |actor| actor.combat_condition_snapshot(ship).expect("resident condition").single().expect("ordinary receiver").stats.clone())
        .await.expect("actor")
}
fn health_change(args: &[Value], owner: i64, ship: i64) -> Option<(i64, [(f64, f64); 3])> {
    use infinity_core::consts::dogma::{ATTR_ARMOR_DAMAGE, ATTR_HULL_DAMAGE, ATTR_SHIELD_CHARGE};
    let [Value::List(rows)] = args else { panic!("attribute change list") };
    let Some(Value::Tuple(first)) = rows.first() else { return None };
    if first.get(1) != Some(&Value::Int(owner)) || first.get(2) != Some(&Value::Int(ship))
        || first.get(3) != Some(&Value::Int(i64::from(ATTR_SHIELD_CHARGE))) { return None; }
    assert_eq!(rows.len(), 3, "shield health row count");
    let attrs = [ATTR_SHIELD_CHARGE, ATTR_ARMOR_DAMAGE, ATTR_HULL_DAMAGE];
    let mut values = [(0.0, 0.0); 3];
    let mut at = 0;
    for (index, item) in rows.iter().enumerate() {
        let row = crate::services::tests::fixture::attribute_change_fields(item);
        assert_eq!(&row[..4], &[Value::str("OnModuleAttributeChange"), Value::Int(owner), Value::Int(ship), Value::Int(i64::from(attrs[index]))]);
        let Value::Int(stamp) = &row[4] else { panic!("health timestamp") };
        let (Value::Float(new), Value::Float(old)) = (&row[5], &row[6]) else { panic!("health values") };
        assert_eq!(row[7], Value::None);
        if index == 0 { at = *stamp; }
        values[index] = (*new, *old);
    }
    Some((at, values))
}


async fn damage_commit(space: &mut Receiver, source: i64, weapon: i32, phase_start: i64) -> (i64, [(f64, f64); 3], i64, f64) {
    let mut pending = None;
    for _ in 0..300 {
        while let Ok((event, args)) = space.rx.try_recv() {
            if event == "OnModuleAttributeChanges" {
                let Some((at, values)) = health_change(&args, space.owner, space.ship) else { continue };
                assert!(pending.is_none(), "one incoming damage commit precedes its report");
                pending = Some((at, values));
            } else if event == "OnDamageMessage" {
                let [payload] = args.as_slice() else { panic!("damage message shape") };
                if infinity_service::values::value_field(payload, "source") != Some(&Value::Int(source))
                    || infinity_service::values::value_field(payload, "weapon") != Some(&Value::Int(i64::from(weapon))) { continue; }
                let quality = infinity_service::values::value_field(payload, "hitQuality").and_then(Value::as_int).expect("hit quality");
                let damage = infinity_service::values::value_field(payload, "damage").and_then(Value::as_float).expect("damage");
                if damage == 0.0 {
                    assert_eq!(quality, crate::services::effects::weapons::hit_quality(0.0), "zero incoming report is a miss");
                    continue;
                }
                let (at, values) = pending.take().expect("positive report follows health commit");
                if at < phase_start { continue; }
                return (at, values, quality, damage);
            }
        }
        assert!(space.client.world.after(space.system, 100).await, "actor stopped during incoming damage");
    }
    panic!("no matching incoming damage commit");
}

async fn incoming_shield_hit(space: &mut Receiver, drone: i64, weapon: i32, raw: [f64; 4], stats: &crate::services::combat::groups_health::ShipStats, phase_start: i64) -> (i64, f64, f64) {
    let ship = space.ship;
    let (original, scalars, sampled_at) = space.client.world.with(space.system, move |actor| (
        actor.ship_condition(ship), actor.combat_health_scalars(ship), infinity_core::time::filetime_now(),
    )).await.expect("actor");
    let original = original.expect("target health");
    let weighted: f64 = raw.iter().zip(stats.resonance[0]).map(|(amount, resonance)| amount * resonance).sum();
    assert!(weighted.is_finite() && weighted > 0.0, "incoming typed damage has positive shield application");
    let (at, values, quality, damage) = damage_commit(space, drone, weapon, phase_start).await;
    let (new, old) = values[0];
    assert_eq!([values[1], values[2]], [(original.1, original.1), (original.2, original.2)], "armor and hull damage rows retain their original values on the shield-only commit: phase_start={phase_start} sampled_at={sampled_at} scalars={scalars:?} commit_at={at} source={drone} weapon={weapon} quality={quality} damage={damage}");
    assert!(old > new && new > 0.0 && damage > 0.0, "real shield-only damage");
    assert!(((old - new) - damage).abs() <= damage.abs() * 1e-6 + 1e-8, "commit shield loss matches native report");
    let multiplier = damage / weighted;
    assert!(multiplier.is_finite() && multiplier > 0.0, "nonzero resonance yields nonzero application");
    assert!([-1e-9, 0.0, 1e-9].into_iter().any(|epsilon| crate::services::effects::weapons::hit_quality(multiplier + epsilon) == quality), "reported quality matches typed damage and native resonance");
    (at, old, new)
}

async fn recharge_window(attacker: &mut Receiver, receiver: &mut Receiver, drone: i64, weapon: i32, raw: [f64; 4], stats: &crate::services::combat::groups_health::ShipStats, prior: (i64, f64, f64), live: bool) -> f64 {
    use infinity_dogma::{runtime::RuntimeReceiverKey};
    use crate::space::drone::DroneOrder;
    let (world, system, ship, owner) = (receiver.client.world.clone(), receiver.system, receiver.ship, attacker.owner);
    assert!(!crate::services::drones::settings::current(owner).aggressive, "attacker drone stays passive after return");
    let generation = world.with(system, move |actor| actor.drone(drone).expect("attacker drone").order_generation()).await.expect("actor");
    return_home(attacker, drone).await;
    let sample = move |actor: &mut crate::space::System| {
        let record = actor.drone(drone).expect("attacker drone");
        assert!(record.order_generation() != generation && record.owner() == owner
            && matches!(record.order(), DroneOrder::ReturnHome | DroneOrder::Idle) && record.target().is_none(), "incoming attack stopped");
        let active = actor.runtime_collection_state(RuntimeReceiverKey::Ship(ship)).iter().any(|&(id, value, _)| id == 9 && value == -90.0);
        assert_eq!(active, live, "recharge window stays in its PANIC phase");
        let condition = actor.combat_condition_snapshot(ship).expect("receiver condition").single().expect("ordinary receiver").clone();
        let shield = actor.ship_condition(ship).expect("receiver health").0;
        (condition, shield, infinity_core::time::filetime_now())
    };
    let (first, first_shield, first_at) = world.with(system, sample).await.expect("actor");
    assert!(stats.shield_tau_ms.is_finite() && stats.shield_tau_ms > 0.0 && first.stats.shield_tau_ms == stats.shield_tau_ms
        && first.stats.max[0] == stats.max[0] && first_shield < stats.max[0], "real damaged shield and current recharge parameters");
    assert!(world.after(system, 1_000).await, "actor stopped during recharge");
    let (second, second_shield, second_at) = world.with(system, sample).await.expect("actor");
    assert_eq!(second.shield_at, first.shield_at, "no incoming health commit during recharge window");
    assert!(second.stats.shield_tau_ms == stats.shield_tau_ms && second.stats.max[0] == stats.max[0]
        && second_shield > first_shield && second_shield < stats.max[0] && second_at > first_at, "native shield recharges while attacks are stopped");
    let first_gap = 1.0 - (first_shield / stats.max[0]).sqrt();
    let second_gap = 1.0 - (second_shield / stats.max[0]).sqrt();
    let seconds = (second_at - first_at) as f64 / infinity_core::consts::FILETIME_SECOND as f64;
    let observed_rate = (first_gap / second_gap).ln() / seconds;
    assert!(observed_rate.is_finite() && observed_rate > 0.0, "positive observed normalized recharge rate");
    let resume_at = infinity_core::time::filetime_now();
    engage(attacker, drone, ship).await;
    let next = incoming_shield_hit(receiver, drone, weapon, raw, stats, resume_at).await;
    assert!(next.0 > prior.0 && next.1 > prior.2, "next real damage commit consumes recharged shield");
    observed_rate
}

async fn baseline(attacker: &mut Receiver, victim: &mut Receiver, drone: i64, weapon: i32) {
    let target = victim.ship;
    let before = target_health(victim, target).await;
    launch(attacker, drone).await;
    engage(attacker, drone, target).await;
    positive_damage(victim, drone, weapon, before, "baseline-before-PANIC").await;
}

async fn baseline_hull(scene: &mut super::fixture::Scene, source_index: usize, db: &crate::db::Db, sde: &std::sync::Arc<infinity_sde::Sde>, hull: i32, drone_type: i32, rocks: Vec<i64>) -> (Receiver, Receiver, i64) {
    let mut receiver = receiver_hull(scene, source_index, db, sde, hull, drone_type, None, &[], false).await;
    let mut target = receiver_hull(scene, source_index, db, sde, hull, drone_type, None, &[], false).await;
    crate::services::drones::tests::fixture::train_drone(db, sde, &receiver.client.world, receiver.owner, drone_type).await;
    crate::services::effects::tests::fixture::publish_fit(db, &receiver.client.world, receiver.system, receiver.owner, receiver.ship).await;
    let drone_data = sde.types.get(drone_type).expect("drone type");
    let volume = drone_data.volume.expect("drone volume");
    let bandwidth = drone_data.attribute(infinity_core::consts::dogma::ATTR_DRONE_BANDWIDTH_USED).expect("drone bandwidth");
    let ship = receiver.ship;
    let (capacity, available) = receiver.client.world.with(receiver.system, move |system| system.resident_fit(ship, |fit, _| (
        fit.dogma.value(infinity_dogma::Key::Ship, infinity_core::consts::dogma::ATTR_DRONE_CAPACITY),
        fit.dogma.value(infinity_dogma::Key::Ship, infinity_core::consts::dogma::ATTR_DRONE_BANDWIDTH),
    ))).await.expect("actor").expect("receiver fit");
    assert!(volume > 0.0 && bandwidth > 0.0 && volume * 2.0 <= capacity && bandwidth * 2.0 <= available, "two ordinary drones fit actual bay and bandwidth");
    let source = scene.at(source_index);
    let (world, system, source_ship, source_owner, module) = (source.client.world.clone(), source.system, source.fixture.ship, source.fixture.character, source.module);
    let (victim, owner) = (target.ship, receiver.owner);
    let drone_fit = crate::services::fit::Fit::drone(db, sde.clone(), owner, receiver.drone).await.expect("drone fit");
    let drone_spec = crate::services::drones::worker::spec(&drone_fit.dogma, infinity_dogma::Key::Drone(receiver.drone), drone_type).expect("drone spec");
    let drone_radius = f64::from(drone_data.radius.expect("native drone radius") as f32);
    assert!(drone_radius.is_finite() && drone_radius > 0.0 && drone_spec.optimal_range.is_finite()
        && drone_spec.optimal_range > 0.0 && drone_spec.control_range.is_finite() && drone_spec.control_range > 0.0,
        "native drone geometry must be valid");
    let clearance = drone_radius + drone_spec.optimal_range * 0.5 + 100.0;
    let control = drone_spec.control_range;
    let drone_target_range = drone_spec.max_target_range;
    assert!(drone_target_range.is_finite() && drone_target_range >= 0.0, "native drone target range must be valid");
    let check = move |actor: &crate::space::System, rock: i64, points: [[f64; 3]; 3]| {
        use infinity_dogma::Key;
        use infinity_core::consts::dogma::{ATTR_MAX_RANGE, ATTR_MAX_TARGET_RANGE};
        let Some((source_ball, receiver_ball, target_ball, rock_ball)) = actor.ball(source_ship)
            .zip(actor.ball(ship)).zip(actor.ball(victim)).zip(actor.ball(rock))
            .map(|(((a, b), c), d)| (a, b, c, d)) else { return false };
        let Some((source_range, receiver_range, target_range, panic_range)) = actor.resident_fit(source_ship, |fit, _|
            (fit.dogma.value(Key::Ship, ATTR_MAX_TARGET_RANGE), fit.dogma.value(Key::Module(module), ATTR_MAX_RANGE)))
            .zip(actor.resident_fit(ship, |fit, _| fit.dogma.value(Key::Ship, ATTR_MAX_TARGET_RANGE)))
            .zip(actor.resident_fit(victim, |fit, _| fit.dogma.value(Key::Ship, ATTR_MAX_TARGET_RANGE)))
            .map(|(((source_range, panic_range), receiver_range), target_range)| (source_range, receiver_range, target_range, panic_range))
            else { return false };
        let radii = [f64::from(source_ball.radius), f64::from(receiver_ball.radius), f64::from(target_ball.radius)];
        let rock_pos = rock_ball.position_at(actor.now_ms());
        let gap = |point, radius: f64| (crate::space::dist(point, rock_pos) - radius - f64::from(rock_ball.radius)).max(0.0);
        let separation = crate::space::dist(points[1], points[2]);
        source_range.is_finite() && receiver_range.is_finite() && target_range.is_finite() && panic_range.is_finite()
            && gap(points[0], radii[0]) < source_range && gap(points[1], radii[1]) < receiver_range
            && (crate::space::dist(points[0], points[1]) - radii[0] - radii[1]).max(0.0) <= panic_range
            && (separation - radii[1] - radii[2]).max(0.0) < receiver_range
            && (separation - radii[1] - radii[2]).max(0.0) < target_range && separation < control
            && (drone_target_range == 0.0 || separation <= drone_target_range)
            && (0..3).all(|i| (i + 1..3).all(|j| crate::space::dist(points[i], points[j]) > radii[i] + radii[j]))
            && points.iter().zip(radii).all(|(&point, radius)| point.iter().all(|v| v.is_finite())
                && clear_pose(actor, point, radius.max(clearance), &[source_ship, ship, victim]))
    };
    let candidates = rocks;
    let (rock, points) = world.with(system, move |actor| {
        let now = actor.now_ms();
        [(0, 1.0), (0, -1.0), (1, 1.0), (1, -1.0), (2, 1.0), (2, -1.0)].into_iter().find_map(|(axis, sign)| {
            let rock = candidates.iter().filter_map(|&id| actor.ball(id).map(|ball| (id, ball.position_at(now), ball.radius)))
                .max_by(|a, b| (sign * a.1[axis] + f64::from(a.2)).total_cmp(&(sign * b.1[axis] + f64::from(b.2))))?;
            let radii = [actor.ball(source_ship)?.radius, actor.ball(ship)?.radius, actor.ball(victim)?.radius].map(f64::from);
            let mut point = rock.1;
            point[axis] += sign * (f64::from(rock.2) + clearance + radii[0] + 100.0);
            let mut points = [point; 3];
            points[1][axis] += sign * (radii[0] + radii[1] + 2.0 * drone_radius + 100.0);
            points[2][axis] += sign * (radii[0] + 2.0 * radii[1] + radii[2] + 4.0 * drone_radius + 200.0);
            check(actor, rock.0, points).then_some((rock.0, points))
        })
    }).await.expect("actor").expect("no collision-clear six-axis layout satisfying native lock, control and PANIC ranges");
    super::prove_rock(scene.at(source_index), sde, rock).await;
    super::lock_rock(scene.at(source_index), db, rock).await;
    for (id, point) in [(source_ship, points[0]), (ship, points[1]), (victim, points[2])] {
        super::place_at(&world, system, id, point).await;
    }
    assert!(world.with(system, move |actor| check(actor, rock, points)
        && [source_ship, ship, victim].into_iter().zip(points).all(|(id, point)|
            actor.sample_position(id) == Some(point))
        && crate::services::combat::targeting_charges::targets_of(source_owner).contains(&rock)).await.expect("actor"),
        "published layout retains the source lock and native geometry");
    let source = scene.at(source_index);
    crate::services::drones::tests::resources::fleet::form_fleet(&mut source.client, source.system, source.fixture.character, source.fixture.ship, receiver.owner, receiver.ship).await.expect("receiver fleet");
    let drone = receiver.drone;
    baseline(&mut receiver, &mut target, drone, drone_type).await;
    (receiver, target, rock)
}

async fn panic_drone(scene: &mut super::fixture::Scene, source_index: usize, db: &crate::db::Db, receiver: &mut Receiver, target: &mut Receiver, drone_type: i32, rock: i64, hull: i32) {
    use crate::services::effects::parameters::SourceInputs;
    use infinity_dogma::{runtime::RuntimeReceiverKey};
    let captured = capture_drone(receiver, receiver.drone).await;
    let SourceInputs::Turret(before) = &captured else { panic!("ordinary turret source") };
    let raw_before = before.raw;
    let parameters_before = before.parameters;
    let direct_before = before.direct_damage;
    assert!(before.spool.is_none(), "ordinary drone capture has no spool");
    assert!(raw_before.iter().any(|value| *value > 0.0), "baseline typed damage");
    assert!(!crate::services::fleets::same_fleet(receiver.owner, target.owner), "incoming attacker is outside the PANIC fleet");
    crate::services::drones::tests::fixture::train_drone(db, &target.client.sde, &target.client.world, target.owner, drone_type).await;
    crate::services::effects::tests::fixture::publish_fit(db, &target.client.world, target.system, target.owner, target.ship).await;
    super::drain(&mut receiver.rx);
    let attacker_drone = target.drone;
    launch(target, attacker_drone).await;
    engage(target, attacker_drone, receiver.ship).await;
    let attacker_capture = capture_drone(target, attacker_drone).await;
    let SourceInputs::Turret(attacker_turret) = &attacker_capture else { panic!("incoming turret source") };
    let incoming_raw = attacker_turret.raw;
    assert!(incoming_raw.iter().all(|value| value.is_finite() && *value >= 0.0)
        && incoming_raw.iter().any(|value| *value > 0.0), "incoming attacker has positive typed damage");
    let baseline_shield = shield_stats(receiver).await;
    assert!(baseline_shield.max[0].is_finite() && baseline_shield.max[0] > 0.0, "native shield capacity");
    assert!(baseline_shield.resonance[0].iter().all(|value| value.is_finite() && *value > 0.0), "native baseline shield resonance");
    assert!(baseline_shield.max[1..].iter().all(|value| value.is_finite() && *value > 0.0)
        && baseline_shield.resonance[1..].iter().flatten().all(|value| value.is_finite() && *value >= 0.0), "native armor and hull damage parameters");
    let baseline_health = target_health(receiver, receiver.ship).await;
    let baseline_start = infinity_core::time::filetime_now();
    let baseline_hit = incoming_shield_hit(receiver, attacker_drone, drone_type, incoming_raw, &baseline_shield, baseline_start).await;
    let health = target_health(receiver, receiver.ship).await;
    assert_eq!((health.1, health.2), (baseline_health.1, baseline_health.2), "baseline shield hit preserves original armor and hull damage");
    let baseline_rate = recharge_window(target, receiver, attacker_drone, drone_type, incoming_raw, &baseline_shield, baseline_hit, false).await;
    let baseline_movement = movement(receiver).await;
    assert!(baseline_movement.0 > 0.0 && baseline_movement.1 > 0.0 && baseline_movement.2 > 0.0, "real baseline movement values");
    timed_lock(receiver, rock, baseline_movement.0).await;
    let (scene_tx, mut scene_rx) = tokio::sync::mpsc::unbounded_channel();
    receiver.client.world.observe(receiver.system, receiver.owner, receiver.ship, scene_tx).await.expect("receiver observer");
    let (world, system, ship, owner, drone) = (receiver.client.world.clone(), receiver.system, receiver.ship, receiver.owner, receiver.drone);
    assert!(!crate::services::drones::settings::current(owner).aggressive, "original drone stays passive after return");
    let generation = world.with(system, move |actor| actor.drone(drone).expect("original drone").order_generation()).await.expect("actor");
    return_home(receiver, drone).await;
    assert!(world.with(system, move |actor| actor.drone(drone).is_some_and(|record| record.order_generation() != generation
        && record.owner() == owner && record.controller() == Some(ship) && record.target().is_none()
        && matches!(record.order(), crate::space::drone::DroneOrder::ReturnHome | crate::space::drone::DroneOrder::Idle))).await.expect("actor"),
        "original drone remains resident and stops attacking");
    tokio::time::timeout(std::time::Duration::from_secs(30), crate::space::effects_support::effect_fifo_barrier(&world, system))
        .await.expect("effect fence deadline").expect("effect fence completion");
    super::drain(&mut target.rx);
    super::accepted(scene.at(source_index), db, infinity_core::consts::dogma::EFFECT_INDUSTRIAL_INVULNERABILITY, "source").await;
    let ship = receiver.ship;
    let world = receiver.client.world.clone();
    let system = receiver.system;
    let runtime = world.with(system, move |actor| actor.runtime_collection_state(RuntimeReceiverKey::Ship(ship))).await.expect("actor");
    assert!(runtime.iter().any(|&(id, value, _)| id == 58 && value == -100.0), "receiver landed panic");
    let observed_expiry_ms = runtime.iter().find(|&&(id, value, _)| id == 58 && value == -100.0).and_then(|&(_, _, expiry)| expiry);
    let modified_movement = (baseline_movement.0 * 0.25, baseline_movement.1 * 2.0, baseline_movement.2 * 0.5);
    wait_movement(receiver, &mut scene_rx, modified_movement).await;
    let landed_movement = movement(receiver).await;
    timed_lock(receiver, rock, landed_movement.0).await;
    assert!(world.with(system, move |actor| actor.runtime_collection_state(RuntimeReceiverKey::Ship(ship))
        .iter().any(|&(id, value, _)| id == 58 && value == -100.0)).await.expect("actor"), "panic remains landed throughout modified scan lock");
    let landed_shield = shield_stats(receiver).await;
    assert_eq!(&landed_shield.max[1..], &baseline_shield.max[1..], "PANIC preserves native armor and hull capacities");
    assert_eq!(&landed_shield.resonance[1..], &baseline_shield.resonance[1..], "PANIC preserves every native armor and hull resonance");
    let floor = infinity_config::game().combat.resonance_floor;
    assert!(floor.is_finite() && floor > 0.0 && landed_shield.max[0] == baseline_shield.max[0], "positive floor and unchanged native shield capacity");
    assert!((landed_shield.shield_tau_ms - baseline_shield.shield_tau_ms * 0.1).abs() <= baseline_shield.shield_tau_ms.abs() * 1e-6, "PANIC applies the native recharge-time binding");
    assert!(landed_shield.resonance[0].iter().all(|value| (*value - floor).abs() < 1e-9), "native shield resonance reaches its configured positive floor");
    let current_attacker = capture_drone(target, attacker_drone).await;
    let SourceInputs::Turret(current_turret) = &current_attacker else { panic!("incoming turret source") };
    assert_eq!(current_turret.raw, incoming_raw, "incoming nonfleet drone remains unsuppressed");
    let landed_start = infinity_core::time::filetime_now();
    let landed_hit = incoming_shield_hit(receiver, attacker_drone, drone_type, incoming_raw, &landed_shield, landed_start).await;
    let health = target_health(receiver, receiver.ship).await;
    assert_eq!((health.1, health.2), (baseline_health.1, baseline_health.2), "live PANIC shield hit preserves original armor and hull damage");
    let landed_rate = recharge_window(target, receiver, attacker_drone, drone_type, incoming_raw, &landed_shield, landed_hit, true).await;
    assert!((landed_rate / baseline_rate - 10.0).abs() < 1.0, "measured native recharge rate follows the PANIC binding");
    assert!(world.with(system, move |actor| actor.runtime_collection_state(RuntimeReceiverKey::Ship(ship))
        .iter().any(|&(id, value, _)| id == 58 && value == -100.0)).await.expect("actor"), "PANIC remains live through incoming shield hit");
    let running = capture_drone(receiver, receiver.drone).await;
    let SourceInputs::Turret(zero) = &running else { panic!("running turret source") };
    assert!(zero.raw.iter().all(|value| *value == 0.0), "fresh drone damage suppressed");
    let zero_parameters = zero.parameters;
    let zero_direct = zero.direct_damage;
    assert!(zero.spool.is_none(), "running drone capture has no spool");
    assert_eq!(before.raw, raw_before, "prior capture unchanged after landing");
    assert_eq!(before.parameters, parameters_before, "prior capture parameters unchanged after landing");
    assert_eq!(before.direct_damage, direct_before, "prior capture domain unchanged after landing");
    assert!(before.spool.is_none(), "prior capture spool unchanged after landing");
    let health = target_health(target, target.ship).await;
    engage(receiver, drone, target.ship).await;
    wait_zero_hit(target, receiver.drone, drone_type, "original-reengaged", hull, receiver.owner, receiver.ship, observed_expiry_ms).await;
    let after = target_health(target, target.ship).await;
    assert!(after.0 >= health.0 && after.1 <= health.1 && after.2 <= health.2, "natural attempt causes no health loss");
    let reserve = receiver.reserve_drone;
    let owner = receiver.owner;
    let original = receiver.drone;
    let items = infinity_storage::dao::items::loading::load_items(db, infinity_storage::dao::items::loading::ItemQuery::Id(reserve)).await.expect("reserve item");
    let [item] = items.as_slice() else { panic!("one reserve drone item") };
    assert!(item.owner_id == owner && item.location_id == ship && item.flag_id == infinity_core::consts::FLAG_DRONE_BAY
        && item.type_id == drone_type && item.singleton && item.quantity == 1, "reserve is the owned bay singleton");
    let fit = crate::services::fit::Fit::drone(db, receiver.client.sde.clone(), owner, reserve).await.expect("reserve drone fit");
    let volume = receiver.client.sde.types.get(drone_type).and_then(|data| data.volume).expect("drone volume");
    let bay = infinity_storage::dao::items::loading::capacity_snapshot(db, ship).await.expect("current drone bay");
    let mut bay_volume = 0.0;
    for item in bay.items.iter().filter(|item| item.flag_id == infinity_core::consts::FLAG_DRONE_BAY) {
        let item_volume = receiver.client.sde.types.get(item.type_id).and_then(|data| data.volume).expect("bay item volume");
        assert!(item.quantity > 0 && item_volume.is_finite() && item_volume > 0.0, "valid bay item");
        bay_volume += item_volume * item.quantity as f64;
    }
    assert!(bay.items.iter().any(|item| item.item_id == reserve), "reserve appears in current bay");
    let required = fit.dogma.value(infinity_dogma::Key::Drone(reserve), infinity_core::consts::dogma::ATTR_DRONE_BANDWIDTH_USED);
    let (active, used, original_current, still_landed, limits) = world.with(system, move |actor| {
        let (active, used) = actor.drones().filter(|drone| drone.controller() == Some(ship))
            .fold((0usize, 0.0), |(count, sum), drone| (count + 1, sum + drone.spec().bandwidth));
        let original_current = actor.drone(original).is_some_and(|drone| drone.owner() == owner && drone.controller() == Some(ship));
        let still_landed = actor.runtime_collection_state(RuntimeReceiverKey::Ship(ship)).iter().any(|&(id, value, _)| id == 58 && value == -100.0);
        let limits = actor.resident_fit(ship, |fit, _| (
            fit.dogma.value(infinity_dogma::Key::Ship, infinity_core::consts::dogma::ATTR_DRONE_CAPACITY),
            fit.dogma.value(infinity_dogma::Key::Ship, infinity_core::consts::dogma::ATTR_DRONE_BANDWIDTH),
            fit.dogma.value(infinity_dogma::Key::Char, infinity_core::consts::dogma::ATTR_MAX_ACTIVE_DRONES),
        )).expect("resident receiver fit");
        (active, used, original_current, still_landed, limits)
    }).await.expect("actor");
    let (capacity, bandwidth, maximum) = limits;
    assert!(still_landed && original_current && active == 1, "original drone and panic remain current");
    assert!(volume.is_finite() && volume > 0.0 && bay_volume <= capacity && required.is_finite() && required > 0.0
        && used + required <= bandwidth && (active + 1) as f64 <= maximum, "current bay, bandwidth and active limit admit reserve");
    let health = target_health(target, target.ship).await;
    launch(receiver, reserve).await;
    let (owner_current, still_landed) = world.with(system, move |actor| (
        actor.drone(reserve).is_some_and(|drone| drone.owner() == owner && drone.controller() == Some(ship)),
        actor.runtime_collection_state(RuntimeReceiverKey::Ship(ship)).iter().any(|&(id, value, _)| id == 58 && value == -100.0),
    )).await.expect("actor");
    assert!(owner_current && still_landed, "new drone belongs to receiver while panic remains landed");
    let new_capture = capture_drone(receiver, reserve).await;
    let SourceInputs::Turret(new_turret) = &new_capture else { panic!("new turret source") };
    assert!(new_turret.raw.iter().all(|value| *value == 0.0), "new launch uses current owner inputs");
    let new_raw = new_turret.raw;
    let new_parameters = new_turret.parameters;
    let new_direct = new_turret.direct_damage;
    assert!(new_turret.spool.is_none(), "new drone capture has no spool");
    engage(receiver, reserve, target.ship).await;
    wait_zero_hit(target, reserve, drone_type, "reserve-new", hull, receiver.owner, receiver.ship, observed_expiry_ms).await;
    assert!(world.with(system, move |actor| actor.runtime_collection_state(RuntimeReceiverKey::Ship(ship))
        .iter().any(|&(id, value, _)| id == 58 && value == -100.0)).await.expect("actor"), "panic remains landed through new drone attempt");
    let after = target_health(target, target.ship).await;
    assert!(after.0 >= health.0 && after.1 <= health.1 && after.2 <= health.2, "new drone causes no health loss");
    assert_eq!(before.raw, raw_before, "baseline capture unchanged after new launch");
    assert_eq!(before.parameters, parameters_before, "baseline parameters unchanged after new launch");
    assert_eq!(before.direct_damage, direct_before, "baseline domain unchanged after new launch");
    assert!(before.spool.is_none() && zero.raw.iter().all(|value| *value == 0.0), "previous captures unchanged after new launch");
    assert_eq!(zero.parameters, zero_parameters, "running capture parameters unchanged after new launch");
    assert_eq!(zero.direct_damage, zero_direct, "running capture domain unchanged after new launch");
    assert!(zero.spool.is_none(), "running capture spool unchanged after new launch");
    for _ in 0..1000 {
        let runtime = world.with(system, move |actor| actor.runtime_collection_state(RuntimeReceiverKey::Ship(ship))).await.expect("actor");
        if runtime.is_empty() { break; }
        assert!(world.after(system, 100).await, "actor stopped before expiry");
    }
    assert!(world.with(system, move |actor| actor.runtime_collection_state(RuntimeReceiverKey::Ship(ship))).await.expect("actor").is_empty(), "receiver expired");
    wait_movement(receiver, &mut scene_rx, baseline_movement).await;
    let restored_movement = movement(receiver).await;
    timed_lock(receiver, rock, restored_movement.0).await;
    world.unobserve(receiver.owner);
    let restored_shield = shield_stats(receiver).await;
    assert_eq!(&restored_shield.max[1..], &baseline_shield.max[1..], "expiry preserves native armor and hull capacities");
    assert_eq!(&restored_shield.resonance[1..], &baseline_shield.resonance[1..], "expiry preserves every native armor and hull resonance");
    assert_eq!(restored_shield.max[0], baseline_shield.max[0], "native shield capacity after expiry");
    assert!((restored_shield.shield_tau_ms - baseline_shield.shield_tau_ms).abs() <= baseline_shield.shield_tau_ms.abs() * 1e-6, "native recharge time restores after expiry");
    assert!(restored_shield.resonance[0].iter().zip(baseline_shield.resonance[0])
        .all(|(current, baseline)| (*current - baseline).abs() < 1e-9), "native shield resonance restores after expiry");
    let restored_attacker = capture_drone(target, attacker_drone).await;
    let SourceInputs::Turret(restored_attacker_turret) = &restored_attacker else { panic!("incoming turret source") };
    assert_eq!(restored_attacker_turret.raw, incoming_raw, "incoming attacker remains unsuppressed after expiry");
    let restored_start = infinity_core::time::filetime_now();
    let restored_hit = incoming_shield_hit(receiver, attacker_drone, drone_type, incoming_raw, &restored_shield, restored_start).await;
    let health = target_health(receiver, receiver.ship).await;
    assert_eq!((health.1, health.2), (baseline_health.1, baseline_health.2), "post-expiry shield hit preserves original armor and hull damage");
    let restored_rate = recharge_window(target, receiver, attacker_drone, drone_type, incoming_raw, &restored_shield, restored_hit, false).await;
    assert!((restored_rate / baseline_rate - 1.0).abs() < 0.1, "measured native recharge rate restores after expiry");
    let restored = capture_drone(receiver, receiver.drone).await;
    let SourceInputs::Turret(restored_turret) = &restored else { panic!("restored turret source") };
    assert!(restored_turret.raw.iter().any(|value| value.is_finite() && *value > 0.0), "fresh original drone damage restored");
    let restored_reserve = capture_drone(receiver, reserve).await;
    let SourceInputs::Turret(restored_new) = &restored_reserve else { panic!("restored reserve turret source") };
    assert!(restored_new.raw.iter().any(|value| value.is_finite() && *value > 0.0), "fresh reserve drone damage restored");
    assert_eq!(before.raw, raw_before, "prior capture unchanged after expiry");
    assert_eq!(before.parameters, parameters_before, "prior parameters unchanged after expiry");
    assert_eq!(before.direct_damage, direct_before, "prior domain unchanged after expiry");
    assert!(before.spool.is_none(), "prior spool unchanged after expiry");
    assert!(zero.raw.iter().all(|value| *value == 0.0), "landed capture unchanged after expiry");
    assert_eq!(zero.parameters, zero_parameters, "landed parameters unchanged after expiry");
    assert_eq!(zero.direct_damage, zero_direct, "landed domain unchanged after expiry");
    assert!(zero.spool.is_none(), "landed spool unchanged after expiry");
    assert_eq!(new_turret.raw, new_raw, "new launch capture unchanged after expiry");
    assert_eq!(new_turret.parameters, new_parameters, "new launch parameters unchanged after expiry");
    assert_eq!(new_turret.direct_damage, new_direct, "new launch domain unchanged after expiry");
    assert!(new_turret.spool.is_none(), "new launch spool unchanged after expiry");
    for drone in [receiver.drone, reserve] {
        super::drain(&mut target.rx);
        let health = target_health(target, target.ship).await;
        positive_damage(target, drone, drone_type, health, "natural-expiry").await;
    }
}

async fn consumer_hull(scene: &mut super::fixture::Scene, source_index: usize, db: &crate::db::Db, sde: &std::sync::Arc<infinity_sde::Sde>, hull: i32, drone_type: i32) {
    super::fit_lock(scene.at(source_index), db).await;
    let center = super::field_center(scene.at(source_index)).await;
    let field = scene.at(source_index).fixture.ship;
    let rocks = super::grow(scene, db, field, center, crate::space::asteroids::Field::Ore).await;
    let (mut receiver, mut target, rock) = baseline_hull(scene, source_index, db, sde, hull, drone_type, rocks).await;
    panic_drone(scene, source_index, db, &mut receiver, &mut target, drone_type, rock, hull).await;
}


