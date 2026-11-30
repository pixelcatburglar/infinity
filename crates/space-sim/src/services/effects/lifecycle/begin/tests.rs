//! One admitted projectile cycle retains its owner. The next prepared token
//! is captured before collection 59, and the original resolver refuses it.
//! A fitted launcher keeps the same owner: its first paid flight stays alive
//! through the block, and the next prepared launch is refused before payment.
use super::*;
use crate::lua::events::GameEvent;
use crate::services::combat::damage::DamageSource;
use crate::services::combat::ATTR_DAMAGE;
use crate::services::combat::targeting_charges::{add_target_ctx, compatible_charge, load_ammo_core, targets_of};
use crate::services::effects::parameters::MemberPacket;
use crate::services::effects::tests::fixture::{self, InSpace};
use crate::services::effects::weapons::{fire_missile, fire_turret, TurretResolution};
use infinity_service::identity::Identity;
use crate::services::tests::fixture::{cleanup_ship, create_ship, ShipFixture, ShipLocation};
use crate::space::dbuff::TimedRuntimeInput;
use infinity_core::consts::dogma::{ATTR_ACTIVATION_BLOCKED, ATTR_AOE_CLOUD_SIZE, ATTR_AOE_DAMAGE_REDUCTION_FACTOR, ATTR_AOE_VELOCITY, ATTR_ARMOR_EM_DAMAGE_RESONANCE, ATTR_ARMOR_EXPLOSIVE_DAMAGE_RESONANCE, ATTR_ARMOR_HP, ATTR_ARMOR_KINETIC_DAMAGE_RESONANCE, ATTR_ARMOR_THERMAL_DAMAGE_RESONANCE, ATTR_BUFF_DURATION, ATTR_EXPLOSION_DELAY, ATTR_MAX_TARGET_RANGE, ATTR_MAX_VELOCITY, ATTR_QUANTITY, ATTR_REQUIRED_SKILLS, ATTR_SHIELD_CAPACITY, ATTR_SHIELD_EM_DAMAGE_RESONANCE, ATTR_SHIELD_EXPLOSIVE_DAMAGE_RESONANCE, ATTR_SHIELD_KINETIC_DAMAGE_RESONANCE, ATTR_SHIELD_THERMAL_DAMAGE_RESONANCE, ATTR_STRUCTURE_EM_DAMAGE_RESONANCE, ATTR_STRUCTURE_EXPLOSIVE_DAMAGE_RESONANCE, ATTR_STRUCTURE_HP, ATTR_STRUCTURE_KINETIC_DAMAGE_RESONANCE, ATTR_STRUCTURE_THERMAL_DAMAGE_RESONANCE, EFFECT_DOT_MISSILE_LAUNCHING, EFFECT_INDUSTRIAL_INVULNERABILITY, EFFECT_PROJECTILE_FIRED, EFFECT_USE_MISSILES};
use infinity_core::consts::{CATEGORY_MODULE, CATEGORY_SHIP, FLAG_CARGO};
use marshal::Value;
use std::sync::Arc;

const LAYER_RESONANCE: [[i32; 4]; 3] = [
    [ATTR_SHIELD_EM_DAMAGE_RESONANCE, ATTR_SHIELD_THERMAL_DAMAGE_RESONANCE, ATTR_SHIELD_KINETIC_DAMAGE_RESONANCE, ATTR_SHIELD_EXPLOSIVE_DAMAGE_RESONANCE],
    [ATTR_ARMOR_EM_DAMAGE_RESONANCE, ATTR_ARMOR_THERMAL_DAMAGE_RESONANCE, ATTR_ARMOR_KINETIC_DAMAGE_RESONANCE, ATTR_ARMOR_EXPLOSIVE_DAMAGE_RESONANCE],
    [ATTR_STRUCTURE_EM_DAMAGE_RESONANCE, ATTR_STRUCTURE_THERMAL_DAMAGE_RESONANCE, ATTR_STRUCTURE_KINETIC_DAMAGE_RESONANCE, ATTR_STRUCTURE_EXPLOSIVE_DAMAGE_RESONANCE],
];

fn selected_turret(sde: &infinity_sde::Sde) -> (i32, i32) {
    let collection = sde.dbuffs.get(59).expect("collection 59");
    let module = sde.types.iter().find(|data| {
        data.published == Some(true)
            && crate::services::effects::registry::activation_in_scope(sde, data.type_id, EffectKind::Turret)
            && data.effects().iter().any(|row| row.effect_id == EFFECT_PROJECTILE_FIRED)
            && crate::services::combat::targeting_charges::requires_loaded_charge(sde, data.type_id)
            && collection.modifiers.iter().any(|row| row.modifier.func == "LocationRequiredSkillModifier"
                && row.modifier.modified == ATTR_ACTIVATION_BLOCKED
                && row.modifier.skill.is_some_and(|skill| ATTR_REQUIRED_SKILLS.iter().any(|attribute| data.fit_attribute(*attribute) == Some(skill as f64))))
    }).expect("published projectile selected by collection 59");
    let charge = sde.types.iter().find(|data| data.published == Some(true)
        && compatible_charge(sde, module.type_id, data.type_id)
        && ATTR_DAMAGE.iter().any(|attribute| data.attribute(*attribute).is_some_and(|value| value.is_finite() && value > 0.0)))
        .expect("published damaging compatible charge").type_id;
    (module.type_id, charge)
}

fn turret_packet(cycle: &Cycle) -> &crate::services::effects::parameters::TurretInputs {
    match cycle.inputs.members.first().map(|member| &member.packet) {
        Some(MemberPacket::Turret(inputs)) => inputs,
        _ => panic!("captured projectile has no turret packet"),
    }
}

fn notices(rx: &mut tokio::sync::mpsc::UnboundedReceiver<(String, Vec<Value>)>) -> Vec<(String, Vec<Value>)> {
    std::iter::from_fn(|| rx.try_recv().ok()).collect()
}

fn layer_survives(raw: [f64; 4], resonance: [[f64; 4]; 3], layers: [f64; 3]) -> Result<(), usize> {
    let mut remaining = raw;
    for (layer, row) in resonance.iter().enumerate() {
        let absorbed: f64 = remaining.iter().zip(row).map(|(amount, resonance)| amount * resonance.max(0.0)).sum();
        if !(layers[layer] > absorbed) { return Err(layer); }
        let scale = if absorbed == 0.0 { 0.0 } else { (absorbed - layers[layer]).max(0.0) / absorbed };
        remaining = remaining.map(|value| value * scale);
    }
    Ok(())
}

async fn ready_charge(space: &mut InSpace, ship: i64, module: i64, system: i64, charge: i32) -> (i32, i64, bool) {
    let stack = space.fixture.items.iter().copied().find(|item| *item != module).expect("cargo charge");
    load_ammo_core(&mut space.client, ship, vec![module], vec![stack], Some(ship)).await.expect("load charge");
    let marker = { crate::services::combat::state().reloading.get(&module).copied() };
    if let Some(marker) = marker {
        crate::services::combat::targeting_charges::tests::wait_marker(module, marker).await;
    }
    let (_, loaded_kind, loaded_quantity, pending) = space.client.world.with(system, move |s| s.loaded_effective(ship, module)).await.flatten().expect("loaded charge");
    assert_eq!((loaded_kind, loaded_quantity >= 2, pending), (charge, true, false));
    (loaded_kind, loaded_quantity, pending)
}

async fn lock_target(space: &mut InSpace, identity: &Identity, character: i64, system: i64, victim: i64, db: &crate::db::Db) {
    let cx = crate::services::combat::Ctx::from_identity(identity, db, &space.client.world, Some(system), space.client.notify_tx.clone()).expect("pilot context");
    add_target_ctx(&cx, victim, false).await.expect("lock");
    let mut locked_notice = false;
    for _ in 0..50 {
        locked_notice |= notices(&mut space.rx).iter().any(|(event, args)| event == "OnTarget" && args.first() == Some(&Value::str("add")) && args.get(1) == Some(&Value::Int(victim)));
        if targets_of(character).contains(&victim) && locked_notice { break; }
        assert!(space.client.world.after(system, 100).await, "actor stopped before lock");
    }
    assert!(targets_of(character).contains(&victim) && locked_notice, "completed lock notice");
}

fn matched_damage(rows: &[(String, Vec<Value>)], weapon: i32, source: i64, target: i64) -> usize {
    rows.iter().filter(|(event, args)| event == "OnDamageMessage" && args.first().is_some_and(|row| {
        row.get("weapon") == Some(&Value::Int(i64::from(weapon)))
            && (row.get("target") == Some(&Value::Int(target)) || row.get("source") == Some(&Value::Int(source)))
    })).count()
}

fn charge_quantity(rows: &[(String, Vec<Value>)], ship: i64, flag: i32, kind: i32) -> Vec<(i64, i64)> {
    rows.iter().filter(|(event, _)| event == "OnModuleAttributeChanges").flat_map(|(_, args)| args.first().and_then(Value::items).into_iter().flatten()).filter_map(|row| {
        let fields = row.items()?;
        (fields.get(2) == Some(&crate::services::combat::targeting_charges::charge_key(ship, flag, kind))
            && fields.get(3).and_then(Value::as_int) == Some(i64::from(ATTR_QUANTITY)))
            .then(|| (fields.get(5).and_then(Value::as_int).unwrap_or_default(), fields.get(6).and_then(Value::as_int).unwrap_or_default()))
    }).collect()
}

fn fixture_receipts(events: impl IntoIterator<Item = crate::space::combat_facts::CapturedEvent>, source_ship: i64, module: i64, target: i64) -> usize {
    events.into_iter().filter(|captured| match &captured.event {
        GameEvent::DamageApplied { source, target: victim, module_id, .. } =>
            source.item_id == source_ship && *module_id == Some(module) && victim.item_id == target,
        GameEvent::LossSettled { victim, final_blow, .. } =>
            victim.item_id == target || final_blow.is_some_and(|blow| blow.item_id == source_ship),
        _ => false,
    }).count()
}

struct Owned {
    space: Option<InSpace>,
    victim: Option<ShipFixture>,
    cycle: Option<Cycle>,
    attempt: Option<crate::services::effects::space_source::PreparedCombatAttempt>,
}

async fn release(db: &crate::db::Db, owned: &mut Owned) -> Result<(), String> {
    let mut errors = Vec::new();
    drop(owned.attempt.take());
    if let Some(cycle) = owned.cycle.take() {
        let system = cycle.cx.system_id;
        let world = cycle.cx.world.clone();
        if world.with(system, move |s| super::super::end::cycle_stop(s, cycle)).await.is_none() {
            errors.push("cycle stop actor unavailable".to_string());
        } else if !world.after(system, 0).await {
            errors.push("cycle stop barrier failed".to_string());
        }
    }
    let world = owned.space.as_ref().map(|space| space.client.world.clone());
    if let Some(space) = owned.space.take() {
        if let Err(panic) = crate::tests::catch_scenario(fixture::teardown(db, space)).await {
            errors.push(format!("source teardown panicked: {panic:?}"));
        }
    }
    if let Some(victim) = owned.victim.take() {
        if let Err(error) = cleanup_ship(db, world.as_deref(), victim).await {
            errors.push(format!("victim cleanup: {error}"));
        }
    }
    if errors.is_empty() { Ok(()) } else { Err(errors.join("; ")) }
}

#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL pointing to a dedicated initialized database"]
async fn carried_prepared_turret_refuses_after_runtime_block() {
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = crate::tests::shared_sde(&db).await;
    let (module_type, charge) = selected_turret(&sde);
    let duration = sde.dogma.effect(EFFECT_PROJECTILE_FIRED).and_then(|effect| effect.duration_attribute_id).expect("duration");
    let cargo = [crate::services::tests::fixture::ShipItemSpec { type_id: charge, flag_id: FLAG_CARGO, quantity: 2, singleton: false, online: false, attributes: &[] }];
    let mut owned = Owned { space: None, victim: None, cycle: None, attempt: None };
    owned.space = Some(fixture::in_space(&db, &sde, module_type, EFFECT_PROJECTILE_FIRED, &[(duration, fixture::DURATION_MS)], &cargo, None, None).await);
    let (ship, module, system, character) = {
        let space = owned.space.as_ref().expect("source");
        (space.fixture.ship, space.module, space.system, space.fixture.character)
    };
    let result = crate::tests::catch_scenario(async {
        let space = owned.space.as_mut().expect("source");
        let charge_data = sde.types.get(charge).expect("charge");
        let victim_type = sde.types.iter().find(|data| {
            data.published == Some(true) && data.category_id == Some(CATEGORY_SHIP)
                && [ATTR_STRUCTURE_HP, ATTR_ARMOR_HP, ATTR_SHIELD_CAPACITY].iter().all(|attribute| data.attribute(*attribute).is_some_and(|value| value.is_finite() && value > 0.0))
                && LAYER_RESONANCE.iter().flatten().any(|attribute| data.attribute(*attribute).is_some_and(|resonance| resonance.is_finite() && resonance > 0.0)
                    && ATTR_DAMAGE.iter().zip(LAYER_RESONANCE.iter().flatten()).any(|(damage, resonance_attribute)| *resonance_attribute == *attribute && charge_data.attribute(*damage).is_some_and(|raw| raw.is_finite() && raw > 0.0)))
        }).expect("resonant damageable hull").type_id;
        let victim = create_ship(&db, victim_type, ShipLocation::Space { system }, &[]).await.expect("space victim");
        let victim_ship = victim.ship;
        owned.victim = Some(victim);
        let source_pos = space.client.world.ball(system, ship).await.expect("source ball").pos;
        fixture::admit(&db, &space.client.world, system, fixture::ball(victim_ship, victim_type, owned.victim.as_ref().expect("victim").character, None, source_pos[0] + 1.0)).await;
        space.client.world.with(system, move |s| s.set_ball_position(victim_ship, [source_pos[0] + 1.0, source_pos[1], source_pos[2]], |_, _| true)).await.expect("position queued");
        assert!(space.client.world.after(system, 0).await, "position barrier");
        let (optimal, falloff) = {
            let effect = crate::services::effects::registry::resolve(&sde, EFFECT_PROJECTILE_FIRED).expect("projectile effect");
            let range = effect.attribute(crate::services::effects::registry::EffectAttribute::Range).expect("range attribute");
            let falloff = effect.attribute(crate::services::effects::registry::EffectAttribute::Falloff);
            space.client.world.with(system, move |s| s.resident_fit(ship, |fit, _| {
                (fit.dogma.value(infinity_dogma::Key::Module(module), range), falloff.map(|attribute| fit.dogma.value(infinity_dogma::Key::Module(module), attribute)).unwrap_or(0.0))
            })).await.expect("actor").expect("source fit")
        };
        let sampled = space.client.world.with(system, move |s| {
            let source = s.sample_position(ship).expect("sampled source");
            let target = s.sample_position(victim_ship).expect("sampled victim");
            source.iter().zip(target).map(|(left, right)| left - right).map(|delta| delta * delta).sum::<f64>().sqrt()
        }).await.expect("actor");
        assert!(sampled <= optimal + falloff.max(0.0), "victim inside effective projectile range");
        let (_, loaded_quantity, _) = ready_charge(space, ship, module, system, charge).await;
        let identity = Identity::from_session(&space.client.session);
        lock_target(space, &identity, character, system, victim_ship, &db).await;
        let name = fixture::effect_name(&sde, EFFECT_PROJECTILE_FIRED);
        let admitted = super::super::activation::admit_activation(&identity, &db, &space.client.world, &sde, Some(system), space.client.notify_tx.clone(), space.client.login.user_id, module, &name, Some(victim_ship), 1, None, None, |_| Ok(())).await.expect("admission");
        let super::super::activation::Admission::Cycle { cycle, lock } = admitted else { panic!("admission returned a completed value") };
        drop(lock);
        let owner = cycle.owner.generation.clone();
        let native = cycle.owner.combat_generations.iter().find(|member| member.module_id == module).expect("native member").generation;
        let cycle = space.client.world.with(system, move |s| super::super::capture_start(s, cycle, s.now_ms())).await.expect("actor").expect("capture");
        let inputs = turret_packet(&cycle);
        assert!(!inputs.direct_damage && inputs.spool.is_none());
        let (optimal_parameter, falloff_parameter, tracking, signature) = inputs.parameters;
        assert!([optimal_parameter, falloff_parameter, tracking, signature].iter().all(|value| value.is_finite()));
        assert!(inputs.raw.iter().copied().any(|value| value.is_finite() && value > 0.0));
        let maximum_multiplier = 3.0_f64;
        let maximum_raw = inputs.raw.map(|value| value * maximum_multiplier);
        let health = space.client.world.with(system, move |s| s.combat_health_scalars(victim_ship)).await.expect("actor").expect("victim health");
        let (max_layers, current_damage) = health;
        let current_layers = [current_damage[0], (max_layers[1] - current_damage[1]).max(0.0), (max_layers[2] - current_damage[2]).max(0.0)];
        let victim_data = sde.types.get(victim_type).expect("victim type");
        let resonance = LAYER_RESONANCE.map(|layer| layer.map(|attribute| victim_data.attribute(attribute).unwrap_or(1.0).max(0.0)));
        if let Err(layer) = layer_survives(maximum_raw, resonance, current_layers) { panic!("layer {layer} survives wrecking payload"); }
        let (destiny, mut scene) = tokio::sync::mpsc::unbounded_channel();
        space.client.world.observe(system, character, ship, destiny).await.expect("scene observer");
        let started = super::begin_cycle(cycle).await.expect("first cycle");
        let (_, cycle, deadline) = started;
        owned.cycle = Some(cycle);
        let cycle = owned.cycle.as_ref().expect("retained cycle");
        assert!(deadline.is_none() && cycle.cycles == 1 && Arc::ptr_eq(&cycle.owner.generation, &owner));
        let active_owner = owner.clone();
        assert!(space.client.world.with(system, move |s| {
            crate::services::combat::state().active.get(&module).is_some_and(|active| Arc::ptr_eq(&active.stop, &active_owner) && !active.forced_inactive)
                && s.resident_fit(ship, |fit, _| fit.dogma.module_state(module)) == Some(Some((true, true)))
        }).await.expect("actor"));
        let loaded_after_first = space.client.world.with(system, move |s| s.loaded_effective(ship, module)).await.expect("actor").expect("paid charge");
        assert_eq!(loaded_after_first.2, loaded_quantity - 1, "legal first round paid");
        assert!(space.client.world.after(system, 0).await, "first report barrier");
        let charge_flag = owned.cycle.as_ref().expect("retained cycle").modules[0].flag;
        let first_notices = notices(&mut space.rx);
        let first_debit = charge_quantity(&first_notices, ship, charge_flag, charge);
        assert!(first_debit.iter().any(|(new, old)| *old == loaded_quantity && *new == loaded_quantity - 1), "legal first debit notice");
        assert!(matched_damage(&first_notices, module_type, ship, victim_ship) > 0, "first shot report");
        let _legal_fx = fixture::fx_count(&mut scene, module, 1);
        space.client.world.flush_positions().await.expect("first checkpoint");
        let baseline_receipts = space.client.world.with(system, move |s| {
            let checkpoint = crate::space::snapshot::capture_fact_checkpoint(s).expect("baseline checkpoint");
            checkpoint.map(|checkpoint| fixture_receipts(checkpoint.events(), ship, module, victim_ship)).unwrap_or(0)
        }).await.expect("actor");
        let memberships = space.client.world.with(system, move |s| (s.combat_membership_generation(ship), s.combat_membership_generation(victim_ship))).await.expect("actor");
        let cycle = owned.cycle.as_mut().expect("retained cycle");
        let attempt = super::super::combat_source::prepare_combat_source(cycle, module, Some(module_type)).await.expect("prepare").expect("prepared token");
        owned.attempt = Some(attempt);
        let facts = owned.attempt.as_ref().expect("attempt").facts();
        assert_eq!((facts.sequence, facts.module_id, facts.effect_id, facts.weapon_type_id), (2, Some(module), Some(i64::from(EFFECT_PROJECTILE_FIRED)), Some(module_type)));
        let attempt = owned.attempt.take().expect("attempt");
        let (current, attempt) = space.client.world.with(system, move |s| (attempt.activation_current(s), attempt)).await.expect("actor");
        owned.attempt = Some(attempt);
        assert!(current, "attempt current before block");
        let raw = turret_packet(owned.cycle.as_ref().expect("retained cycle")).raw;
        let loaded_baseline = loaded_after_first;
        let health_baseline = space.client.world.with(system, move |s| s.ship_condition(victim_ship)).await.expect("actor").expect("health baseline");
        let capacitor_baseline = crate::services::combat::groups_health::capacitor_snapshot(&db, &space.client.world, system, ship).await.expect("capacitor").expect("source capacitor").level;
        let _drained_baseline = notices(&mut space.rx);
        let attempt = owned.attempt.take().expect("attempt");
        let block_owner = owner.clone();
        let (accepted, attempt) = space.client.world.with(system, move |s| {
            let current = attempt.activation_current(s);
            let accepted = s.land_runtime_inputs(&[TimedRuntimeInput {
                receiver: infinity_dogma::runtime::RuntimeReceiverKey::Ship(ship), collection_id: 59,
                source: infinity_dogma::runtime::RuntimeSourceKey { producer: infinity_dogma::runtime::PANIC_NAMESPACE, source_id: module, incarnation: native },
                value: 1.0, expires_at_ms: s.now_ms().saturating_add(fixture::DURATION_MS as i64),
            }]);
            let blocked = s.resident_fit(ship, |fit, _| crate::services::effects::lifecycle::activation_blocked(&fit.dogma, module)) == Some(true);
            let state = s.resident_fit(ship, |fit, _| fit.dogma.module_state(module));
            let inactive = crate::services::combat::state().active.get(&module).is_some_and(|active| active.forced_inactive && Arc::ptr_eq(&active.stop, &block_owner));
            ((current, accepted, blocked, state, inactive), attempt)
        }).await.expect("actor");
        owned.attempt = Some(attempt);
        assert!(accepted.0 && accepted.1 == 1 && accepted.2 && accepted.4 && accepted.3 == Some(Some((true, false))), "same generation blocked");
        assert_eq!(space.client.world.with(system, move |s| (s.combat_membership_generation(ship), s.combat_membership_generation(victim_ship), targets_of(character).contains(&victim_ship), s.ball(victim_ship).is_some())).await.expect("actor"), (memberships.0, memberships.1, true, true));
        let attempt = owned.attempt.take().expect("same attempt");
        let cycle = owned.cycle.as_ref().expect("retained cycle");
        let source_type = space.client.world.ball(system, ship).await.expect("source").type_id;
        let resolution = fire_turret(&cycle.cx, turret_packet(cycle), &cycle.modules[0], victim_ship, cycle.illegal, None, attempt).await.expect("resolver");
        assert!(matches!(resolution, TurretResolution::NotFired));
        assert!(space.client.world.after(system, 0).await, "resolver barrier");
        assert_eq!(space.client.world.with(system, move |s| s.loaded_effective(ship, module)).await.expect("actor"), Some(loaded_baseline));
        let health_after = space.client.world.with(system, move |s| s.ship_condition(victim_ship)).await.expect("actor").expect("health after refusal");
        assert!(health_after.1 == health_baseline.1 && health_after.2 == health_baseline.2 && health_after.0 + 1e-6 >= health_baseline.0, "no post-baseline layer loss");
        let capacitor_after = crate::services::combat::groups_health::capacitor_snapshot(&db, &space.client.world, system, ship).await.expect("capacitor").expect("source capacitor").level;
        assert!(capacitor_after + 1e-6 >= capacitor_baseline, "no post-baseline capacitor debit");
        let after = notices(&mut space.rx);
        assert_eq!(matched_damage(&after, module_type, ship, victim_ship), 0, "no post-baseline damage report");
        assert!(charge_quantity(&after, ship, charge_flag, charge).is_empty(), "no post-baseline charge debit");
        assert_eq!(fixture::fx_count(&mut scene, module, 1), 0, "refusal publishes no module-start FX");
        let receipts = space.client.world.with(system, move |s| {
            let checkpoint = crate::space::snapshot::capture_fact_checkpoint(s).expect("refusal checkpoint");
            checkpoint.map(|checkpoint| fixture_receipts(checkpoint.events(), ship, module, victim_ship)).unwrap_or(0)
        }).await.expect("actor");
        assert_eq!(receipts, baseline_receipts, "no pending post-baseline damage or loss receipt");
        let cycle = owned.cycle.as_ref().expect("cycle alive");
        let illegal = cycle.illegal;
        let replay = space.client.world.with(system, move |s| s.apply_damage(victim_ship, raw, DamageSource {
            attacker_id: Some(character), attacker_ball_id: Some(ship), source_ship_id: Some(ship), source_ship_type: Some(source_type), weapon_type_id: Some(module_type), facts: Some(facts), illegal, ..Default::default()
        }, false)).await.expect("actor");
        assert!(matches!(replay, Err(crate::space::combat_facts::Refusal::Replay)));
        assert!(owned.cycle.is_some(), "original cycle alive after replay");
        let replay_health = space.client.world.with(system, move |s| s.ship_condition(victim_ship)).await.expect("actor").expect("health after replay");
        assert!(replay_health.1 == health_after.1 && replay_health.2 == health_after.2 && replay_health.0 + 1e-6 >= health_after.0, "replay caused no layer loss");
        assert_eq!(space.client.world.with(system, move |s| s.loaded_effective(ship, module)).await.expect("actor"), Some(loaded_baseline));
        let replay_notices = notices(&mut space.rx);
        assert_eq!(matched_damage(&replay_notices, module_type, ship, victim_ship), 0, "replay added no report");
        assert!(charge_quantity(&replay_notices, ship, charge_flag, charge).is_empty(), "replay added no charge debit");
        assert_eq!(fixture::fx_count(&mut scene, module, 1), 0, "replay publishes no module-start FX");
        let replay_receipts = space.client.world.with(system, move |s| {
            let checkpoint = crate::space::snapshot::capture_fact_checkpoint(s).expect("replay checkpoint");
            checkpoint.map(|checkpoint| fixture_receipts(checkpoint.events(), ship, module, victim_ship)).unwrap_or(0)
        }).await.expect("actor");
        assert_eq!(replay_receipts, baseline_receipts, "replay added no pending receipt");
        let replay_capacitor = crate::services::combat::groups_health::capacitor_snapshot(&db, &space.client.world, system, ship).await.expect("capacitor").expect("source capacitor").level;
        assert!(replay_capacitor + 1e-6 >= capacitor_after, "replay caused no capacitor debit");
    }).await;
    let cleanup = release(&db, &mut owned).await;
    match (result, cleanup) {
        (Ok(()), Ok(())) => {}
        (Err(panic), Ok(())) => std::panic::resume_unwind(panic),
        (Ok(()), Err(error)) => panic!("cleanup failed: {error}"),
        (Err(panic), Err(error)) => panic!("scenario panic: {panic:?}; cleanup failed: {error}"),
    }
}

fn selected_launcher(sde: &infinity_sde::Sde) -> (i32, i32) {
    let collection = sde.dbuffs.get(59).expect("collection 59");
    let module = sde.types.iter().find(|data| {
        data.published == Some(true)
            && crate::services::effects::registry::activation_in_scope(sde, data.type_id, EffectKind::Missile)
            && data.effects().iter().any(|row| row.effect_id == EFFECT_USE_MISSILES)
            && crate::services::combat::targeting_charges::requires_loaded_charge(sde, data.type_id)
            && data.group_id != Some(crate::services::effects::defenders::GROUP_MISSILE_LAUNCHER_DEFENDER)
            && collection.modifiers.iter().any(|row| row.modifier.func == "LocationRequiredSkillModifier"
                && row.modifier.modified == ATTR_ACTIVATION_BLOCKED
                && row.modifier.skill.is_some_and(|skill| ATTR_REQUIRED_SKILLS.iter().any(|attribute| data.fit_attribute(*attribute) == Some(skill as f64))))
    }).expect("published ordinary launcher selected by collection 59");
    let charge = sde.types.iter().find(|data| data.published == Some(true)
        && compatible_charge(sde, module.type_id, data.type_id)
        && !data.effects().iter().any(|row| row.effect_id == EFFECT_DOT_MISSILE_LAUNCHING)
        && data.group_id != Some(crate::services::effects::defenders::GROUP_DEFENDER_MISSILE)
        && [ATTR_MAX_VELOCITY, ATTR_EXPLOSION_DELAY, ATTR_AOE_CLOUD_SIZE, ATTR_AOE_VELOCITY, ATTR_AOE_DAMAGE_REDUCTION_FACTOR].iter()
            .all(|attribute| data.attribute(*attribute).is_some_and(|value| value.is_finite() && value > 0.0))
        && ATTR_DAMAGE.iter().any(|attribute| data.attribute(*attribute).is_some_and(|value| value.is_finite() && value > 0.0)))
        .expect("published damaging ordinary missile").type_id;
    (module.type_id, charge)
}

fn missile_packet(cycle: &Cycle) -> &crate::services::effects::parameters::MissileInputs {
    match cycle.inputs.members.first().map(|member| &member.packet) {
        Some(MemberPacket::Missile(inputs)) => inputs,
        _ => panic!("captured launcher has no missile packet"),
    }
}

fn launched_flight(system: &crate::space::System, launcher: i64, ship: i64, charge: i32) -> Option<i64> {
    let mut matches = system.balls().filter_map(|ball| {
        let modules = ball.slim.iter().any(|(key, value)| *key == "launchModules" && value.items().is_some_and(|items| items.iter().any(|item| item.as_int() == Some(launcher))));
        let source = ball.slim.iter().any(|(key, value)| *key == "sourceShipID" && value.as_int() == Some(ship));
        (modules && source && ball.type_id == charge && system.projectile_damageable(ball.id)).then_some(ball.id)
    });
    let first = matches.next();
    assert!(matches.next().is_none(), "one launched flight");
    first
}

fn scene_publication(events: &mut tokio::sync::mpsc::UnboundedReceiver<crate::space::SceneDelivery>, module: i64, ship: i64) -> (usize, usize, Option<(i64, i64)>) {
    let mut fx = 0;
    let mut launches = 0;
    let mut launched = None;
    while let Ok(delivery) = events.try_recv() {
        if matches!(&delivery, crate::space::SceneDelivery::Notify { event: "OnFleetStateChange", .. }) { continue; }
        let batch = crate::space::system::tests::events::destiny(delivery);
        fx += fixture::module_fx_count(&batch, module, 1);
        for event in &batch {
            let marshal::Value::Tuple(envelope) = event else { continue };
            let Some(marshal::Value::Tuple(call)) = envelope.get(1) else { continue };
            if call.first() != Some(&marshal::Value::str("LaunchMissile")) { continue; }
            let Some(marshal::Value::Tuple(args)) = call.get(1) else { continue };
            if args.get(2) != Some(&marshal::Value::Int(ship)) { continue; }
            assert_eq!(args.len(), 5, "LaunchMissile shape");
            launches += 1;
            let missile = args.first().and_then(marshal::Value::as_int).expect("missile");
            let target = args.get(1).and_then(marshal::Value::as_int).expect("target");
            assert!(launched.replace((missile, target)).is_none(), "one ship launch");
        }
    }
    (fx, launches, launched)
}

#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL pointing to a dedicated initialized database"]
async fn carried_launcher_block_preserves_inflight_and_refuses_prepared_launch() {
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = crate::tests::shared_sde(&db).await;
    let (module_type, charge) = selected_launcher(&sde);
    let duration = sde.dogma.effect(EFFECT_USE_MISSILES).and_then(|effect| effect.duration_attribute_id).expect("duration");
    let cargo = [crate::services::tests::fixture::ShipItemSpec { type_id: charge, flag_id: FLAG_CARGO, quantity: 2, singleton: false, online: false, attributes: &[] }];
    let mut owned = Owned { space: None, victim: None, cycle: None, attempt: None };
    let arena = sde.map.stations().filter_map(|station| station.solar_system_id)
        .find(|system| sde.map.system(*system).and_then(|row| row.security).is_some_and(|security| security <= 0.0))
        .expect("null-security station system for lawful missile fire");
    owned.space = Some(fixture::in_space(&db, &sde, module_type, EFFECT_USE_MISSILES, &[(duration, fixture::DURATION_MS)], &cargo, Some(arena), None).await);
    let (ship, module, system, character) = {
        let space = owned.space.as_ref().expect("source");
        (space.fixture.ship, space.module, space.system, space.fixture.character)
    };
    let result = crate::tests::catch_scenario(async {
        let space = owned.space.as_mut().expect("source");
        let victim_type = sde.types.iter().find(|data| {
            data.published == Some(true) && data.category_id == Some(CATEGORY_SHIP)
                && [ATTR_STRUCTURE_HP, ATTR_ARMOR_HP, ATTR_SHIELD_CAPACITY].iter().all(|attribute| data.attribute(*attribute).is_some_and(|value| value.is_finite() && value > 0.0))
                && LAYER_RESONANCE.iter().flatten().all(|attribute| data.attribute(*attribute).is_some_and(|resonance| resonance.is_finite() && resonance > 0.0))
        }).expect("published resonant damageable hull").type_id;
        let victim = create_ship(&db, victim_type, ShipLocation::Space { system }, &[]).await.expect("space victim");
        let victim_ship = victim.ship;
        owned.victim = Some(victim);
        let source_pos = space.client.world.ball(system, ship).await.expect("source ball").pos;
        fixture::admit(&db, &space.client.world, system, fixture::ball(victim_ship, victim_type, owned.victim.as_ref().expect("victim").character, None, source_pos[0] + 1.0)).await;
        space.client.world.with(system, move |s| s.set_ball_position(victim_ship, [source_pos[0] + 1.0, source_pos[1], source_pos[2]], |_, _| true)).await.expect("position queued");
        assert!(space.client.world.after(system, 0).await, "position barrier");
        let source_type = space.client.world.ball(system, ship).await.expect("source").type_id;
        crate::services::tests::fixture::bind_cold(&space.client.world, system, source_type, &[(character, ship)]).await;
        crate::services::tests::fixture::bind_cold(&space.client.world, system, victim_type,
            &[(owned.victim.as_ref().expect("victim").character, victim_ship)]).await;
        let (_, loaded_quantity, _) = ready_charge(space, ship, module, system, charge).await;
        let identity = Identity::from_session(&space.client.session);
        lock_target(space, &identity, character, system, victim_ship, &db).await;
        let name = fixture::effect_name(&sde, EFFECT_USE_MISSILES);
        let admitted = super::super::activation::admit_activation(&identity, &db, &space.client.world, &sde, Some(system), space.client.notify_tx.clone(), space.client.login.user_id, module, &name, Some(victim_ship), 1, None, None, |_| Ok(())).await.expect("admission");
        let super::super::activation::Admission::Cycle { cycle, lock } = admitted else { panic!("admission returned a completed value") };
        drop(lock);
        let owner = cycle.owner.generation.clone();
        let native = cycle.owner.combat_generations.iter().find(|member| member.module_id == module).expect("native member").generation;
        let cycle = space.client.world.with(system, move |s| super::super::capture_start(s, cycle, s.now_ms())).await.expect("actor").expect("capture");
        let inputs = missile_packet(&cycle);
        assert!(inputs.charge == Some(charge) && inputs.dot.is_none());
        assert!([inputs.velocity, inputs.flight_time_ms, inputs.aoe_cloud, inputs.aoe_velocity, inputs.drf].iter().all(|value| value.is_finite() && *value > 0.0));
        assert!(inputs.raw.iter().copied().any(|value| value.is_finite() && value > 0.0));
        let (captured_velocity, captured_flight, captured_raw, captured_cloud, captured_aoe_velocity, captured_drf) = (inputs.velocity, inputs.flight_time_ms, inputs.raw, inputs.aoe_cloud, inputs.aoe_velocity, inputs.drf);
        let reach = captured_velocity * infinity_core::time::ms_to_seconds(captured_flight);
        let (source_radius, target_radius, source_pos, lock_range) = space.client.world.with(system, move |s| {
            let source = s.ball(ship).expect("source");
            let target = s.ball(victim_ship).expect("victim");
            let range = s.resident_fit(ship, |fit, _| fit.dogma.value(infinity_dogma::Key::Ship, ATTR_MAX_TARGET_RANGE)).expect("source fit");
            (f64::from(source.radius), f64::from(target.radius), source.pos, range)
        }).await.expect("actor");
        let limit = reach.min(lock_range);
        let separation = (limit * 0.25).min((limit - source_radius - target_radius) * 0.5);
        assert!(separation > source_radius + target_radius && separation + source_radius + target_radius < reach && separation < lock_range, "captured flight and lock window");
        let (ack, receipt) = tokio::sync::oneshot::channel();
        space.client.world.with(system, move |s| {
            s.set_ball_position(victim_ship, [source_pos[0] + separation, source_pos[1], source_pos[2]], |_, _| true);
            s.queue_destiny_flush(ack);
        }).await.expect("captured position");
        receipt.await.expect("captured position prefix");
        let sampled = space.client.world.with(system, move |s| {
            let source = s.ball(ship).expect("source");
            let target = s.ball(victim_ship).expect("victim");
            let centres = source.pos.iter().zip(target.pos).map(|(left, right)| left - right).map(|delta| delta * delta).sum::<f64>().sqrt();
            (centres, centres - f64::from(source.radius) - f64::from(target.radius), targets_of(character).contains(&victim_ship))
        }).await.expect("actor");
        assert!(sampled.1 > 0.0 && sampled.0 < reach && sampled.0 <= lock_range && sampled.2, "victim inside captured flight and current lock");
        let health = space.client.world.with(system, move |s| s.combat_health_scalars(victim_ship)).await.expect("actor").expect("victim health");
        let (max_layers, current_damage) = health;
        let current_layers = [current_damage[0], (max_layers[1] - current_damage[1]).max(0.0), (max_layers[2] - current_damage[2]).max(0.0)];
        let condition = space.client.world.with(system, move |s| s.combat_condition_snapshot(victim_ship)).await.expect("actor").expect("victim condition");
        if let Err(layer) = layer_survives(captured_raw, condition.single().expect("ordinary victim").stats.resonance, current_layers) { panic!("layer {layer} survives captured payload"); }
        let (destiny, mut scene) = tokio::sync::mpsc::unbounded_channel();
        space.client.world.observe(system, character, ship, destiny).await.expect("scene observer");
        let started = super::begin_cycle(cycle).await.unwrap_or_else(|| panic!("first cycle: {:?}", notices(&mut space.rx)));
        let (_, cycle, deadline) = started;
        owned.cycle = Some(cycle);
        let cycle = owned.cycle.as_ref().expect("retained cycle");
        assert!(deadline.is_none() && cycle.cycles == 1 && Arc::ptr_eq(&cycle.owner.generation, &owner));
        let active_owner = owner.clone();
        assert!(space.client.world.with(system, move |s| {
            crate::services::combat::state().active.get(&module).is_some_and(|active| Arc::ptr_eq(&active.stop, &active_owner) && !active.forced_inactive)
                && s.resident_fit(ship, |fit, _| fit.dogma.module_state(module)) == Some(Some((true, true)))
        }).await.expect("actor"));
        let loaded_after_first = space.client.world.with(system, move |s| s.loaded_effective(ship, module)).await.expect("actor").expect("paid charge");
        assert_eq!(loaded_after_first.2, loaded_quantity - 1, "legal first missile paid");
        let charge_flag = cycle.modules[0].flag;
        let first_notices = notices(&mut space.rx);
        assert!(charge_quantity(&first_notices, ship, charge_flag, charge).iter().any(|(new, old)| *old == loaded_quantity && *new == loaded_quantity - 1), "legal first debit notice");
        let (ack, receipt) = tokio::sync::oneshot::channel();
        space.client.world.with(system, move |s| s.queue_destiny_flush(ack)).await.expect("actor");
        receipt.await.expect("first cycle prefix");
        let flight = tokio::time::timeout(std::time::Duration::from_secs(20), async {
            loop {
                let seen = space.client.world.with(system, move |s| launched_flight(s, module, ship, charge)).await.expect("actor");
                if let Some(id) = seen { return id; }
                assert!(space.client.world.after(system, 100).await, "actor stopped before missile flight");
            }
        }).await.expect("launched missile");
        let guid_publishes = owned.cycle.as_ref().expect("retained cycle").effect.guid.as_deref().and_then(|guid| guid.split(',').next()).is_some();
        let (fx, launches, launched) = scene_publication(&mut scene, module, ship);
        eprintln!("launcher presentation guid_present={guid_publishes} fx={fx} launches={launches} delivered={launched:?} source={ship}");
        assert_eq!((fx, launches, launched), (usize::from(guid_publishes), 1, Some((flight, victim_ship))), "one start and its missile");
        let flight_facts = space.client.world.with(system, move |s| {
            let ball = s.ball(flight).expect("live missile");
            (ball.type_id, ball.owner_id, ball.max_vel)
        }).await.expect("actor");
        assert_eq!((flight_facts.0, flight_facts.1, flight_facts.2), (charge, character, captured_velocity as f32));
        let memberships = space.client.world.with(system, move |s| (s.combat_membership_generation(ship), s.combat_membership_generation(victim_ship))).await.expect("actor");
        let health_before_block = space.client.world.with(system, move |s| s.ship_condition(victim_ship)).await.expect("actor").expect("health before block");
        let cycle = owned.cycle.as_mut().expect("retained cycle");
        let attempt = super::super::combat_source::prepare_combat_source(cycle, module, Some(module_type)).await.expect("prepare").expect("prepared token");
        owned.attempt = Some(attempt);
        let facts = owned.attempt.as_ref().expect("attempt").facts();
        assert_eq!((facts.sequence, facts.module_id, facts.effect_id, facts.weapon_type_id), (2, Some(module), Some(i64::from(EFFECT_USE_MISSILES)), Some(module_type)));
        let attempt = owned.attempt.take().expect("attempt");
        let (current, attempt) = space.client.world.with(system, move |s| (attempt.activation_current(s), attempt)).await.expect("actor");
        owned.attempt = Some(attempt);
        assert!(current, "attempt current before block");
        let loaded_baseline = loaded_after_first;
        let capacitor_baseline = crate::services::combat::groups_health::capacitor_snapshot(&db, &space.client.world, system, ship).await.expect("capacitor").expect("source capacitor").level;
        let _drained = notices(&mut space.rx);
        let attempt = owned.attempt.take().expect("attempt");
        let block_owner = owner.clone();
        // Published PANIC nominal consumer input; no fitted or skill producer claim. Attribute 2535 is milliseconds.
        let panic_type = sde.types.iter().find(|data| data.published == Some(true) && data.category_id == Some(CATEGORY_MODULE) && data.effects().iter().any(|row| row.effect_id == EFFECT_INDUSTRIAL_INVULNERABILITY) && data.attribute(ATTR_BUFF_DURATION).is_some_and(|value| value.is_finite() && value > 0.0)).expect("published panic module").type_id;
        let panic_duration = sde.types.get(panic_type).expect("panic type").attribute(ATTR_BUFF_DURATION).expect("panic buff duration") as i64;
        let (accepted, panic_deadline, attempt) = space.client.world.with(system, move |s| {
            let alive = launched_flight(s, module, ship, charge) == Some(flight);
            let current = attempt.activation_current(s);
            let deadline = s.now_ms().saturating_add(panic_duration);
            let accepted = s.land_runtime_inputs(&[TimedRuntimeInput {
                receiver: infinity_dogma::runtime::RuntimeReceiverKey::Ship(ship), collection_id: 59,
                source: infinity_dogma::runtime::RuntimeSourceKey { producer: infinity_dogma::runtime::PANIC_NAMESPACE, source_id: module, incarnation: native },
                value: 1.0, expires_at_ms: deadline,
            }]);
            let blocked = s.resident_fit(ship, |fit, _| crate::services::effects::lifecycle::activation_blocked(&fit.dogma, module)) == Some(true);
            let state = s.resident_fit(ship, |fit, _| fit.dogma.module_state(module));
            let inactive = crate::services::combat::state().active.get(&module).is_some_and(|active| active.forced_inactive && Arc::ptr_eq(&active.stop, &block_owner));
            ((alive, current, accepted, blocked, state, inactive), deadline, attempt)
        }).await.expect("actor");
        owned.attempt = Some(attempt);
        eprintln!("panic nominal type={panic_type} effect={EFFECT_INDUSTRIAL_INVULNERABILITY} attribute={ATTR_BUFF_DURATION} duration_ms={panic_duration} deadline={panic_deadline}");
        assert!(accepted.0 && accepted.1 && accepted.2 == 1 && accepted.3 && accepted.5 && accepted.4 == Some(Some((true, false))), "same generation blocked while missile flies");
        assert_eq!(space.client.world.with(system, move |s| (s.combat_membership_generation(ship), s.combat_membership_generation(victim_ship), launched_flight(s, module, ship, charge))).await.expect("actor"), (memberships.0, memberships.1, Some(flight)));
        let attempt = owned.attempt.take().expect("same attempt");
        let cycle = owned.cycle.as_ref().expect("retained cycle");
        let frozen = missile_packet(cycle);
        assert_eq!((frozen.charge, frozen.raw, frozen.velocity, frozen.flight_time_ms, frozen.aoe_cloud, frozen.aoe_velocity, frozen.drf, frozen.dot.is_none()), (Some(charge), captured_raw, captured_velocity, captured_flight, captured_cloud, captured_aoe_velocity, captured_drf, true));
        fire_missile(&cycle.cx, frozen, &cycle.modules[0], charge, victim_ship, cycle.illegal, attempt).await.expect("native launch call");
        assert!(space.client.world.after(system, 0).await, "refused launch barrier");
        assert_eq!(space.client.world.with(system, move |s| (s.loaded_effective(ship, module), launched_flight(s, module, ship, charge))).await.expect("actor"), (Some(loaded_baseline), Some(flight)));
        let refused_health = space.client.world.with(system, move |s| s.ship_condition(victim_ship)).await.expect("actor").expect("health after refusal");
        assert!(refused_health.1 == health_before_block.1 && refused_health.2 == health_before_block.2 && refused_health.0 + 1e-6 >= health_before_block.0, "refusal dealt no layer loss");
        let capacitor_after = crate::services::combat::groups_health::capacitor_snapshot(&db, &space.client.world, system, ship).await.expect("capacitor").expect("source capacitor").level;
        assert!(capacitor_after + 1e-6 >= capacitor_baseline, "refusal caused no capacitor debit");
        let refused_notices = notices(&mut space.rx);
        assert_eq!(matched_damage(&refused_notices, module_type, ship, victim_ship), 0, "refusal published no damage");
        assert!(charge_quantity(&refused_notices, ship, charge_flag, charge).is_empty(), "refusal published no charge debit");
        let baseline_receipts = space.client.world.with(system, move |s| {
            let checkpoint = crate::space::snapshot::capture_fact_checkpoint(s).expect("refusal checkpoint");
            checkpoint.map(|checkpoint| fixture_receipts(checkpoint.events(), ship, module, victim_ship)).unwrap_or(0)
        }).await.expect("actor");
        assert_eq!(baseline_receipts, 0, "refused launch added no receipt");
        let source_type = space.client.world.ball(system, ship).await.expect("source").type_id;
        let repeated = super::super::activation::admit_activation(&identity, &db, &space.client.world, &sde, Some(system), space.client.notify_tx.clone(), space.client.login.user_id, module, &name, Some(victim_ship), 1, None, None, |_| Ok(())).await;
        assert!(matches!(&repeated, Ok(super::super::activation::Admission::Complete(marshal::Value::None))), "active repeat returns no new admission: branch={}", match &repeated {
            Ok(super::super::activation::Admission::Complete(marshal::Value::None)) => "ok-complete".to_string(),
            Ok(super::super::activation::Admission::Complete(_)) => "ok-complete-value".to_string(),
            Ok(super::super::activation::Admission::Cycle { .. }) => "ok-cycle".to_string(),
            Err(infinity_service::call::CallError::User { msg, .. }) => format!("user:{msg}"),
            Err(infinity_service::call::CallError::Internal(error)) => format!("internal:{error:#}"),
        });
        assert!(space.client.world.after(system, 0).await, "active repeat barrier");
        let repeated_health = space.client.world.with(system, move |s| s.ship_condition(victim_ship)).await.expect("actor").expect("health after active repeat");
        assert!(repeated_health.1 == refused_health.1 && repeated_health.2 == refused_health.2 && repeated_health.0 + 1e-6 >= refused_health.0, "active repeat dealt no layer loss");
        let repeated_capacitor = crate::services::combat::groups_health::capacitor_snapshot(&db, &space.client.world, system, ship).await.expect("capacitor").expect("source capacitor").level;
        assert!(repeated_capacitor + 1e-6 >= capacitor_after, "active repeat caused no capacitor debit");
        let repeated_notices = notices(&mut space.rx);
        assert_eq!(matched_damage(&repeated_notices, module_type, ship, victim_ship), 0, "active repeat published no damage");
        assert!(charge_quantity(&repeated_notices, ship, charge_flag, charge).is_empty(), "active repeat published no charge debit");
        let repeated_receipts = space.client.world.with(system, move |s| {
            let checkpoint = crate::space::snapshot::capture_fact_checkpoint(s).expect("active repeat checkpoint");
            checkpoint.map(|checkpoint| fixture_receipts(checkpoint.events(), ship, module, victim_ship)).unwrap_or(0)
        }).await.expect("actor");
        assert_eq!(repeated_receipts, 0, "active repeat added no receipt");
        assert_eq!(space.client.world.with(system, move |s| (s.loaded_effective(ship, module), launched_flight(s, module, ship, charge))).await.expect("actor"), (Some(loaded_baseline), Some(flight)));
        let (ack, receipt) = tokio::sync::oneshot::channel();
        space.client.world.with(system, move |s| s.queue_destiny_flush(ack)).await.expect("actor");
        receipt.await.expect("native refusal and active repeat prefix");
        assert_eq!(scene_publication(&mut scene, module, ship), (0, 0, None), "native refusal and active repeat publish nothing");
        let impact_health = tokio::time::timeout(std::time::Duration::from_secs(captured_flight.ceil() as u64 / 1000 + 2), async {
            loop {
                let seen = space.client.world.with(system, move |s| {
                    let gone = launched_flight(s, module, ship, charge).is_none() && s.ball(flight).is_none();
                    let health = s.ship_condition(victim_ship);
                    (gone, health)
                }).await.expect("actor");
                if let (true, Some(health)) = seen { return health; }
                assert!(space.client.world.after(system, 100).await, "actor stopped before missile contact");
            }
        }).await.expect("missile contact");
        assert!(impact_health.0 + 1e-6 < health_before_block.0 || impact_health.1 > health_before_block.1 || impact_health.2 > health_before_block.2, "frozen payload dealt positive damage");
        assert!(space.client.world.after(system, 0).await, "impact report barrier");
        let impact_notices = notices(&mut space.rx);
        assert_eq!(matched_damage(&impact_notices, module_type, ship, victim_ship), 1, "one frozen impact report");
        assert!(charge_quantity(&impact_notices, ship, charge_flag, charge).is_empty(), "impact added no charge debit");
        let impact_receipts = space.client.world.with(system, move |s| {
            let checkpoint = crate::space::snapshot::capture_fact_checkpoint(s).expect("impact checkpoint");
            checkpoint.map(|checkpoint| fixture_receipts(checkpoint.events(), ship, module, victim_ship)).unwrap_or(0)
        }).await.expect("actor");
        assert_eq!(impact_receipts, baseline_receipts + 1, "one frozen damage receipt");
        let settled = impact_health;
        assert!(space.client.world.after(system, 200).await, "terminal redelivery window");
        let retained = space.client.world.with(system, move |s| (s.ship_condition(victim_ship), launched_flight(s, module, ship, charge), s.ball(flight).is_some())).await.expect("actor");
        let retained_health = retained.0.expect("survivor");
        assert!(retained_health.1 == settled.1 && retained_health.2 == settled.2 && retained_health.0 + 1e-6 >= settled.0, "no second impact or recharge reversal");
        assert!(retained.1.is_none() && !retained.2, "original flight ended once");
        let replay = space.client.world.with(system, move |s| s.apply_damage(victim_ship, captured_raw, DamageSource {
            attacker_id: Some(character), attacker_ball_id: Some(ship), source_ship_id: Some(ship), source_ship_type: Some(source_type), weapon_type_id: Some(module_type), facts: Some(facts), illegal: false, ..Default::default()
        }, false)).await.expect("actor");
        assert!(matches!(replay, Err(crate::space::combat_facts::Refusal::Replay)));
        assert!(owned.cycle.is_some(), "original cycle alive after replay");
        let replay_health = space.client.world.with(system, move |s| s.ship_condition(victim_ship)).await.expect("actor").expect("health after replay");
        assert!(replay_health.1 == retained_health.1 && replay_health.2 == retained_health.2 && replay_health.0 + 1e-6 >= retained_health.0, "replay caused no layer loss");
        assert_eq!(space.client.world.with(system, move |s| s.loaded_effective(ship, module)).await.expect("actor"), Some(loaded_baseline));
        let replay_notices = notices(&mut space.rx);
        assert_eq!(matched_damage(&replay_notices, module_type, ship, victim_ship), 0, "replay added no report");
        assert!(charge_quantity(&replay_notices, ship, charge_flag, charge).is_empty(), "replay added no charge debit");
        let replay_receipts = space.client.world.with(system, move |s| {
            let checkpoint = crate::space::snapshot::capture_fact_checkpoint(s).expect("replay checkpoint");
            checkpoint.map(|checkpoint| fixture_receipts(checkpoint.events(), ship, module, victim_ship)).unwrap_or(0)
        }).await.expect("actor");
        assert_eq!(replay_receipts, impact_receipts, "replay added no receipt");
        // The retained activation lifetime ends here; the cycle is consumed by its ordinary stop.
        let cycle = owned.cycle.take().expect("retained cycle");
        space.client.world.with(system, move |s| super::super::end::cycle_stop(s, cycle)).await.expect("actor");
        let (now, blocked) = space.client.world.with(system, move |s| (s.now_ms(), s.resident_fit(ship, |fit, _| crate::services::effects::lifecycle::activation_blocked(&fit.dogma, module)))).await.expect("actor");
        assert!(blocked == Some(true) && now < panic_deadline, "landed runtime still blocks the retired module: type={panic_type} duration={panic_duration} deadline={panic_deadline} now={now} blocked={blocked:?}");
        let stopped = notices(&mut space.rx);
        assert_eq!(matched_damage(&stopped, module_type, ship, victim_ship), 0, "ordinary stop published no damage");
        assert!(charge_quantity(&stopped, ship, charge_flag, charge).is_empty(), "ordinary stop published no charge debit");
        let fresh_loaded = space.client.world.with(system, move |s| s.loaded_effective(ship, module)).await.expect("actor");
        let fresh_health = space.client.world.with(system, move |s| s.ship_condition(victim_ship)).await.expect("actor").expect("health before fresh admission");
        let fresh_capacitor = crate::services::combat::groups_health::capacitor_snapshot(&db, &space.client.world, system, ship).await.expect("capacitor").expect("source capacitor").level;
        let fresh_receipts = space.client.world.with(system, move |s| {
            let checkpoint = crate::space::snapshot::capture_fact_checkpoint(s).expect("fresh baseline");
            checkpoint.map(|checkpoint| fixture_receipts(checkpoint.events(), ship, module, victim_ship)).unwrap_or(0)
        }).await.expect("actor");
        let fresh = super::super::activation::admit_activation(&identity, &db, &space.client.world, &sde, Some(system), space.client.notify_tx.clone(), space.client.login.user_id, module, &name, Some(victim_ship), 1, None, None, |_| Ok(())).await;
        assert!(matches!(&fresh, Err(infinity_service::call::CallError::User { msg, .. }) if msg == infinity_core::messages::MSG_MODULE_IS_BLOCKED), "fresh admission refused by the landed block: branch={}", match &fresh {
            Ok(super::super::activation::Admission::Complete(_)) => "ok-complete".to_string(),
            Ok(super::super::activation::Admission::Cycle { .. }) => "ok-cycle".to_string(),
            Err(infinity_service::call::CallError::User { msg, .. }) => format!("user:{msg}"),
            Err(infinity_service::call::CallError::Internal(error)) => format!("internal:{error:#}"),
        });
        let (ack, receipt) = tokio::sync::oneshot::channel();
        space.client.world.with(system, move |s| s.queue_destiny_flush(ack)).await.expect("actor");
        receipt.await.expect("fresh admission prefix");
        assert_eq!(space.client.world.with(system, move |s| s.loaded_effective(ship, module)).await.expect("actor"), fresh_loaded);
        let health_after_fresh = space.client.world.with(system, move |s| s.ship_condition(victim_ship)).await.expect("actor").expect("health after fresh admission");
        assert!(health_after_fresh.1 == fresh_health.1 && health_after_fresh.2 == fresh_health.2 && health_after_fresh.0 + 1e-6 >= fresh_health.0, "fresh admission dealt no layer loss");
        let capacitor_after_fresh = crate::services::combat::groups_health::capacitor_snapshot(&db, &space.client.world, system, ship).await.expect("capacitor").expect("source capacitor").level;
        assert!(capacitor_after_fresh + 1e-6 >= fresh_capacitor, "fresh admission caused no capacitor debit");
        let fresh_notices = notices(&mut space.rx);
        assert_eq!(matched_damage(&fresh_notices, module_type, ship, victim_ship), 0, "fresh admission published no damage");
        assert!(charge_quantity(&fresh_notices, ship, charge_flag, charge).is_empty(), "fresh admission published no charge debit");
        let receipts_after_fresh = space.client.world.with(system, move |s| {
            let checkpoint = crate::space::snapshot::capture_fact_checkpoint(s).expect("fresh checkpoint");
            checkpoint.map(|checkpoint| fixture_receipts(checkpoint.events(), ship, module, victim_ship)).unwrap_or(0)
        }).await.expect("actor");
        assert_eq!(receipts_after_fresh, fresh_receipts, "fresh admission added no receipt");
        assert_eq!(scene_publication(&mut scene, module, ship), (0, 0, None), "fresh admission publishes no start or launch");
    }).await;
    let cleanup = release(&db, &mut owned).await;
    match (result, cleanup) {
        (Ok(()), Ok(())) => {}
        (Err(panic), Ok(())) => std::panic::resume_unwind(panic),
        (Ok(()), Err(error)) => panic!("cleanup failed: {error}"),
        (Err(panic), Err(error)) => panic!("scenario panic: {panic:?}; cleanup failed: {error}"),
    }
}
