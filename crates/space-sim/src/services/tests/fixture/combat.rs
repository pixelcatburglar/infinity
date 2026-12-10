//! Shared lawful initial weapons and real player dogma activation for service tests.
//! Uses immutable SDE prerequisites and the normal fitting, target-lock, charge,
//! activation and combat owners. Reactivation observes confirmed target departure,
//! current lock range and unavailable charges without extending the kill budget.
//! No synthetic targets, GM damage or test clocks; other refusals fail.
//! Missile combat helpers require the content/services/combat/ships intersection;
//! gateway rail fittings remain available without the combat and ships domains.
use std::{sync::Arc, time::Duration};
use infinity_service::call::{Call, CallError, db_err};
use infinity_storage::{Executor, dao::items};
use infinity_sde::Sde;
use marshal::Value;
use crate::{client::Client, services::{combat::targeting_charges, effects::{fitting, registry, EffectKind}, fit::Fit}};
use infinity_core::consts::FLAG_CARGO;

pub(in crate::services) fn named(sde: &Sde, name: &str) -> i32 {
    let mut rows = sde.types.iter().filter(|ty| ty.published == Some(true) && ty.name.as_deref() == Some(name));
    let id = rows.next().expect("published fixture type must exist in the real SDE").type_id;
    assert!(rows.next().is_none(), "fixture type name must resolve uniquely");
    id
}

/// Called only inside the caller's initial transaction, before pilot admission.
/// Optional replacement lets a combat scene replace Entosis while a hacking
/// scene keeps its analyzer and asks the same fitting policy for another slot.
pub(in crate::services) async fn equip_type(ex: &(impl Executor + ?Sized), sde: &Arc<Sde>, owner: i64,
    ship: i64, old_module: Option<i64>, module_type: i32, additional_types: &[i32]) -> Result<i64, CallError> {
    let hull = items::inventory::type_id(ex, ship).await.map_err(db_err)?.expect("fixture hull");
    let mut types = vec![hull, module_type];
    types.extend_from_slice(additional_types);
    let skills = super::skills::fixture_skills(sde, &types).expect("real fitting prerequisite closure");
    let plan = skills.into_iter().map(|(id, level, points)| (id, (Some(level), points))).collect();
    infinity_storage::dao::skills::training::write_skills(ex, owner, &plan).await.map_err(db_err)?;
    if let Some(old) = old_module {
        let row = infinity_service::items::load_items(ex, sde, items::loading::ItemQuery::Id(old)).await.map_err(db_err)?
            .pop().expect("replaced initial fitting");
        items::combat::delete_charge(ex, ship, row.flag_id).await.map_err(db_err)?;
        items::inventory::delete(ex, old).await.map_err(db_err)?;
    }
    let module = items::transfers::insert(ex, module_type, owner, ship, FLAG_CARGO, 1).await.map_err(db_err)?;
    let flag = fitting::free_slot(ex, sde.clone(), owner, ship, module, module_type).await?
        .expect("initial hull must have a legal free fitting slot");
    let row = infinity_service::items::load_items(ex, sde, items::loading::ItemQuery::Id(module)).await.map_err(db_err)?
        .pop().expect("initial module item");
    assert!(items::inventory::move_item(ex, &row, ship, flag, owner, true).await.map_err(db_err)?);
    let modules = items::fit::modules(ex, ship).await.map_err(db_err)?;
    let mut fit = Fit::load(ex, sde.clone(), owner, ship).await?;
    fitting::validate_fit_loaded(&fit, sde, &modules, module)?;
    fitting::validate_online_loaded(&mut fit, sde, &modules, module)?;
    let hull = infinity_service::items::load_items(ex, sde, items::loading::ItemQuery::Id(ship)).await.map_err(db_err)?
        .pop().expect("initial hull item");
    let row = infinity_service::items::load_items(ex, sde, items::loading::ItemQuery::Id(module)).await.map_err(db_err)?
        .pop().expect("initial fitted module");
    assert_eq!(items::fit::online_many(ex, &hull, &[&row]).await.map_err(db_err)?, 1);
    Ok(module)
}

#[derive(Clone, Copy)]
pub(in crate::services) enum Profile {
    #[cfg(all(feature = "tests-content", feature = "tests-services", feature = "tests-gateway"))]
    Rail,
    #[cfg(all(feature = "tests-content", feature = "tests-services", feature = "tests-combat", feature = "tests-ships"))]
    Missile,
}

pub(in crate::services) struct Loadout {
    pub weapons: Vec<(i64, i32)>,
    pub support: Vec<(i64, i32)>,
}

fn active_effect(sde: &Sde, type_id: i32, weapon: bool) -> i32 {
    let mut effects = sde.types.effects(type_id).iter().filter(|row| match registry::kind(sde, row.effect_id) {
        Some(EffectKind::Turret | EffectKind::Missile) => weapon,
        Some(EffectKind::Projected { .. }) => !weapon,
        _ => false,
    });
    let effect = effects.next().expect("published loadout module must have its supported active effect").effect_id;
    assert!(effects.next().is_none(), "loadout module must have one supported active effect");
    effect
}

/// Complete lawful initial fittings; every module uses the same production
/// slot, prerequisite, CPU/PG and online checks as a normal player fitting.
pub(in crate::services) async fn equip_loadout(ex: &(impl Executor + ?Sized), sde: &Arc<Sde>, owner: i64,
    ship: i64, old_module: Option<i64>, profile: Profile) -> Result<Loadout, CallError> {
    use infinity_core::consts::dogma::ATTR_CAPACITY;
    let (weapon_name, ammo_name, count, skill_names): (&str, &str, usize, &[&str]) = match profile {
        #[cfg(all(feature = "tests-content", feature = "tests-services", feature = "tests-gateway"))]
        Profile::Rail => ("150mm Railgun I", "Iron Charge S", 2, &[
            "Gunnery", "Small Hybrid Turret", "Motion Prediction", "Sharpshooter",
            "Trajectory Analysis", "Rapid Firing", "Surgical Strike"]),
        #[cfg(all(feature = "tests-content", feature = "tests-services", feature = "tests-combat", feature = "tests-ships"))]
        Profile::Missile => ("Rapid Light Missile Launcher I", "Scourge Light Missile", 5, &[
            "Missile Launcher Operation", "Light Missiles", "Rapid Launch", "Missile Bombardment",
            "Missile Projection", "Target Navigation Prediction", "Guided Missile Precision",
            "Warhead Upgrades", "Caldari Cruiser"]),
    };
    let weapon = named(sde, weapon_name);
    let ammunition = named(sde, ammo_name);
    assert!(targeting_charges::compatible_charge(sde, weapon, ammunition), "real compatible loadout ammunition");
    let web = named(sde, "Federation Navy Stasis Webifier");
    let painter = named(sde, "Target Painter I");
    let passive = match profile {
        #[cfg(all(feature = "tests-content", feature = "tests-services", feature = "tests-gateway"))]
        Profile::Rail => Vec::new(),
        #[cfg(all(feature = "tests-content", feature = "tests-services", feature = "tests-combat", feature = "tests-ships"))]
        Profile::Missile => vec![named(sde, "Large Shield Extender I"),
            named(sde, "Ballistic Control System I"), named(sde, "Ballistic Control System I")],
    };
    let skills: Vec<_> = skill_names.iter().map(|name| named(sde, name))
        .chain(std::iter::once(named(sde, "Signature Focusing"))).collect();
    let mut types = vec![weapon, ammunition, web, painter];
    types.extend_from_slice(&passive);
    types.extend_from_slice(&skills);
    let data = sde.types.get(weapon).unwrap();
    let capacity = data.capacity.unwrap_or(0.0).max(data.attribute(ATTR_CAPACITY).unwrap_or(0.0));
    let volume = sde.types.get(ammunition).unwrap().volume.expect("ammunition volume");
    // Same rounding as ordinary reload admission; a rapid-light magazine is
    // 19 rounds, not the old fixture's arbitrary hundred rounds.
    let magazine = (capacity / volume.max(1e-6) + 1e-6).floor() as i64;
    assert!(magazine > 0);
    let mut loadout = Loadout { weapons: Vec::new(), support: Vec::new() };
    for index in 0..count {
        let module = equip_type(ex, sde, owner, ship, (index == 0).then_some(old_module).flatten(), weapon, &types).await?;
        let flag = items::fit::modules(ex, ship).await.map_err(db_err)?.into_iter()
            .find(|row| row.item_id == module).unwrap().flag_id;
        assert!(items::combat::apply_loads(ex, ship, &[(module, flag, ammunition, magazine, 0, None)]).await.map_err(db_err)?);
        loadout.weapons.push((module, active_effect(sde, weapon, true)));
    }
    for type_id in [web, web, painter] {
        let module = equip_type(ex, sde, owner, ship, None, type_id, &types).await?;
        loadout.support.push((module, active_effect(sde, type_id, false)));
    }
    for type_id in passive { equip_type(ex, sde, owner, ship, None, type_id, &types).await?; }
    // Real trained skills and SP, not attribute overrides. Prerequisites for
    // this complete list were installed by equip_type before fitting.
    for skill in skills {
        let rank = infinity_social::skills::training::skill_type(sde, skill).rank;
        infinity_storage::dao::skills::training::set_level(ex, owner, skill, 5,
            infinity_social::skills::formulas::sp_for_level(rank, 5)).await.map_err(db_err)?;
    }
    #[cfg(all(feature = "tests-content", feature = "tests-services", feature = "tests-combat", feature = "tests-ships"))]
    if matches!(profile, Profile::Missile) {
        let reserve = magazine * count as i64 * 2;
        let fit = Fit::load(ex, sde.clone(), owner, ship).await?;
        assert!(reserve as f64 * volume <= fit.dogma.value(infinity_dogma::Key::Ship, ATTR_CAPACITY));
        items::transfers::insert(ex, ammunition, owner, ship, FLAG_CARGO, reserve).await.map_err(db_err)?;
    }
    Ok(loadout)
}

pub(in crate::services) async fn dogma(client: &mut Client, method: &str, args: &[Value]) -> Result<Value, CallError> {
    let system = client.session.int("solarsystemid").unwrap();
    let bind = Value::tuple([Value::Int(system), Value::Int(infinity_core::consts::GROUP_SOLAR_SYSTEM)]);
    crate::services::dispatch(client, &Call { request: None, service: "dogmaIM", method, args,
        kwargs: &Value::Dict(Vec::new()), bound: true, bind_params: Some(&bind) }).await
}

/// Install the one exact-consumer subscriber before gateway or combat actions.
pub(in crate::services) fn init_logging() {
    static LOGGING: std::sync::Once = std::sync::Once::new();
    LOGGING.call_once(|| {
        tracing_subscriber::fmt().with_env_filter(
            "off,infinity_server::services::effects::lifecycle=warn,infinity_server::services::effects::lifecycle::begin=debug,infinity_server::services::effects::lifecycle::end=debug,infinity_server::services::effects::behaviors=warn,infinity_server::services::effects::weapons=trace,infinity_server::gateway::requests=warn")
            .with_test_writer().try_init().expect("exact combat diagnostic must install weapon subscriber");
    });
}

/// None means the target departed before this module accepted its first cycle.
/// A projected effect's name is retained while it awaits range reacquisition.
pub(in crate::services) async fn lock_and_start(client: &mut Client, module: (i64, i32), target: i64, repeat: i64) -> Option<String> {
    init_logging();
    let system = client.session.int("solarsystemid").unwrap();
    let owner = client.session.int("charid").unwrap();
    let world = client.world.clone();
    world.register_pilot(owner, client.notify_tx.clone());
    // The player explicitly chooses full (green) safety; normal crime admission
    // still decides whether the subsequent target action is legal.
    assert_eq!(crate::services::dispatch(client, &Call { request: None, service: "crimewatch", method: "SetSafetyLevel",
        args: &[Value::Int(2)], kwargs: &Value::Dict(Vec::new()), bound: true, bind_params: None })
        .await.unwrap(), Value::None);
    if let Err(error) = dogma(client, "AddTarget", &[Value::Int(target)]).await {
        if departed_target(client, target, &error).await
            || matches!(&error, CallError::User { msg, .. } if msg == infinity_core::messages::MSG_TARGETING_ATTEMPT_CANCELLED)
                && world.ball(system, target).await.is_none() { return None; }
        panic!("{error:?}");
    }
    if !tokio::time::timeout(Duration::from_secs(120), async {
        while !targeting_charges::targets_of(owner).contains(&target) {
            if world.ball(system, target).await.is_none() { return false; }
            assert!(world.after(system, 100).await);
        }
        true
    }).await.expect("real player target lock") { return None; }
    if matches!(registry::kind(&client.sde, module.1), Some(EffectKind::Turret | EffectKind::Missile | EffectKind::Projected { .. })) {
        let ship = client.session.int("shipid").unwrap();
        // This is after the real lock and before Activate, not the later shot sample.
        let snapshot = world.with(system, move |actor| {
            let geometry = actor.sampled_ball(ship).zip(actor.sampled_ball(target)).map(|(source, victim)|
                ((source.pos, source.vel, source.mode, source.max_vel), (victim.pos, victim.vel, victim.mode, victim.max_vel),
                    crate::services::effects::weapons::turret_geometry(&source, &victim)));
            (geometry, actor.combat_health_scalars(ship), actor.combat_health_scalars(target),
                actor.loaded_effective(ship, module.0))
        }).await;
        eprintln!("combat locked-before-activate: module/effect={module:?} target={target} geometry/sourceHP/targetHP/loaded={snapshot:?}");
    }
    let name = client.sde.dogma.effect(module.1).unwrap().name.clone().unwrap();
    if let Err(error) = dogma(client, "Activate", &[Value::Int(module.0), Value::str(&name), Value::Int(target), Value::Int(repeat)]).await {
        if departed_target(client, target, &error).await { return None; }
        if projected_unavailable(client, module.0, module.1, target, &error).await { return Some(name); }
        panic!("{error:?}");
    }
    Some(name)
}

pub(in crate::services) async fn start_loadout(client: &mut Client, loadout: &Loadout, target: i64, repeat: i64) -> Vec<String> {
    let first = *loadout.support.first().expect("web and painter support");
    let Some(name) = lock_and_start(client, first, target, repeat).await else { return Vec::new(); };
    let mut names = vec![name];
    for &(module, effect) in loadout.support.iter().skip(1).chain(&loadout.weapons) {
        let name = client.sde.dogma.effect(effect).unwrap().name.clone().unwrap();
        if let Err(error) = dogma(client, "Activate", &[Value::Int(module), Value::str(&name), Value::Int(target), Value::Int(repeat)]).await {
            if departed_target(client, target, &error).await { break; }
            if projected_unavailable(client, module, effect, target, &error).await {
                names.push(name);
                continue;
            }
            panic!("{error:?}");
        }
        names.push(name);
    }
    names
}

async fn departed_target(client: &mut Client, target: i64, error: &CallError) -> bool {
    matches!(error, CallError::User { msg, .. }
        if msg == infinity_core::messages::MSG_DENIED_ACTIVATE_TARGET_NOT_PRESENT)
        && client.world.ball(client.session.int("solarsystemid").unwrap(), target).await.is_none()
}

async fn projected_unavailable(client: &mut Client, module: i64, effect: i32, target: i64, error: &CallError) -> bool {
    if !matches!(error, CallError::User { msg, .. }
        if msg == infinity_core::messages::MSG_DENIED_ACTIVATE_TARGET_NOT_PRESENT)
        || !matches!(registry::kind(&client.sde, effect), Some(EffectKind::Projected { .. })) {
        return false;
    }
    let system = client.session.int("solarsystemid").unwrap();
    let ship = client.session.int("shipid").unwrap();
    let owner = client.session.int("charid").unwrap();
    if !targeting_charges::targets_of(owner).contains(&target) { return true; }
    let sde = client.sde.clone();
    client.world.with(system, move |actor| {
        let resolved = registry::resolve(&sde, effect).unwrap();
        let Some((source, victim)) = actor.sampled_ball(ship).zip(actor.sampled_ball(target)) else { return true };
        let gap = (crate::space::dist(source.pos, victim.pos) - f64::from(source.radius) - f64::from(victim.radius)).max(0.0);
        let Some((optimal, falloff)) = actor.resident_fit(ship, |fit, _| (
            resolved.attribute(registry::EffectAttribute::Range).map_or(0.0, |a| fit.dogma.value(infinity_dogma::Key::Module(module), a)),
            resolved.attribute(registry::EffectAttribute::Falloff).map_or(0.0, |a| fit.dogma.value(infinity_dogma::Key::Module(module), a)),
        )) else { return false };
        crate::services::effects::range::range_multiplier(gap, optimal, falloff) <= 0.0
    }).await.unwrap_or(false)
}

pub(in crate::services) async fn stop_loadout(client: &mut Client, loadout: &Loadout, names: &[String]) {
    for ((module, _), name) in loadout.support.iter().chain(&loadout.weapons).zip(names) {
        dogma(client, "Deactivate", &[Value::Int(*module), Value::str(name)]).await.unwrap();
    }
}

#[cfg(all(feature = "tests-content", feature = "tests-services", feature = "tests-combat", feature = "tests-ships"))]
pub(in crate::services) async fn reload_weapons(client: &mut Client, ids: &[i64]) {
    let ship = client.session.int("shipid").unwrap();
    let cargo = items::loading::load_items(&client.db, items::loading::ItemQuery::Location(ship)).await.unwrap();
    let ammunition = cargo.iter().filter(|item| item.flag_id == FLAG_CARGO
        && client.sde.types.get(item.type_id).is_some_and(|ty| ty.category_id == Some(infinity_core::consts::CATEGORY_CHARGE)))
        .map(|item| item.item_id).collect();
    targeting_charges::load_ammo_core(client, ship, ids.to_vec(), ammunition, Some(ship)).await.unwrap();
}

#[cfg(all(feature = "tests-content", feature = "tests-services", feature = "tests-combat", feature = "tests-ships"))]
async fn assert_combat_source(client: &mut Client, ship: i64) {
    let character = client.session.int("charid").unwrap();
    assert_eq!(client.session.int("shipid"), Some(ship), "combat cannot continue from a replacement ship");
    assert!(client.world.with(client.session.int("solarsystemid").unwrap(), move |actor|
        actor.pilot_ball(character).is_some_and(|ball| ball.id == ship && ball.char_id == Some(character))
            && matches!(actor.combat_phase(ship), Some(crate::space::combat::CombatPhase::Live))
            && actor.combat_health_scalars(ship).is_some_and(|(max, damage)| max[2] > 0.0 && damage[2] < max[2])).await.unwrap(),
        "paid combat source must remain alive and piloted by its original character");
}
/// Every target dies through paid ordinary missile cycles. Empty magazines
/// reload from real cargo through LoadAmmo, including the SDE reload deadline.
/// Stopped, charged modules reacquire through ordinary movement and targeting;
/// source loss and RPC errors fail, except confirmed departure, current lock-range
/// refusal or confirmed unavailable charges, observed inside the same budget.
#[cfg(all(feature = "tests-content", feature = "tests-services", feature = "tests-combat", feature = "tests-ships"))]
pub(in crate::services) async fn kill(client: &mut Client, loadout: &Loadout, target: i64) {
    kill_inner(client, loadout, None, target).await;
}

#[cfg(all(feature = "tests-content", feature = "tests-services", feature = "tests-combat", feature = "tests-ships"))]
pub(in crate::services) async fn kill_with_repair(client: &mut Client, loadout: &Loadout, repair: (i64, i32), target: i64) {
    kill_inner(client, loadout, Some(repair), target).await;
}

#[cfg(all(feature = "tests-content", feature = "tests-services", feature = "tests-combat", feature = "tests-ships"))]
async fn kill_inner(client: &mut Client, loadout: &Loadout, repair: Option<(i64, i32)>, target: i64) {
    let system = client.session.int("solarsystemid").unwrap();
    let ship = client.session.int("shipid").unwrap();
    let world = client.world.clone();
    assert!(world.with(system, move |actor| actor.is_npc(target)).await.unwrap());
    let mut names = Vec::new();
    let character = client.session.int("charid").unwrap();
    let mut stopped_state = None;
    let ids: Arc<[i64]> = loadout.weapons.iter().map(|&(id, _)| id).collect();
    let death = tokio::time::timeout(Duration::from_secs(180), async {
        // Previous-target retirement and any empty initial magazine are real
        // player actions inside, not extensions of, the same 180-second budget.
        while { let active = crate::services::combat::active_modules();
            loadout.support.iter().chain(&loadout.weapons).any(|(module, _)| active.contains(module)) } {
            assert!(world.after(system, 100).await);
        }
        let weapons = ids.clone();
        let empty_ids = world.with(system, move |actor| weapons.iter().copied().filter(|&module|
            actor.loaded_empty_proof(ship, module)).collect::<Vec<_>>()).await.unwrap();
        if !empty_ids.is_empty() { reload_weapons(client, &empty_ids).await; }
        loop {
            let weapons = ids.clone();
            if world.with(system, move |actor| weapons.iter().copied().all(|module|
                actor.loaded_effective(ship, module).is_some_and(|(_, _, quantity, pending)| quantity > 0 && !pending))).await.unwrap() { break; }
            assert!(world.after(system, 100).await);
        }
        assert_combat_source(client, ship).await;
        names = start_loadout(client, loadout, target, 100).await;
        while world.ball(system, target).await.is_some() {
            assert_combat_source(client, ship).await;
            use infinity_core::consts::dogma::{ATTR_MAX_TARGET_RANGE, ATTR_MAX_RANGE, ATTR_CAPACITOR_NEED};
            use infinity_dogma::Key;
            let active = crate::services::combat::active_modules();
            let stopped: Vec<_> = loadout.support.iter().chain(&loadout.weapons)
                .filter(|(module, _)| !active.contains(module)).copied().collect();
            let repair_stopped = repair.filter(|(module, _)| !active.contains(module));
            let locked = targeting_charges::targets_of(character).contains(&target);
            if stopped.is_empty() && repair_stopped.is_none() {
                stopped_state = None;
                assert!(world.after(system, 100).await);
                continue;
            }
            let weapons = ids.clone();
            let modules: Vec<_> = stopped.iter().copied().chain(repair_stopped).collect();
            let sde = client.sde.clone();
            let snapshot = world.with(system, move |actor| {
                assert!(actor.pilot_ball(character).is_some_and(|ball| ball.id == ship)
                    && actor.ball(ship).is_some_and(|ball| ball.char_id == Some(character))
                    && matches!(actor.combat_phase(ship), Some(crate::space::combat::CombatPhase::Live))
                    && actor.combat_health_scalars(ship).is_some_and(|(max, damage)| max[2] > 0.0 && damage[2] < max[2]),
                    "paid combat source must remain alive and piloted by its original character");
                let geometry = actor.sampled_ball(ship).zip(actor.sampled_ball(target)).map(|(source, victim)|
                    (crate::space::dist(source.pos, victim.pos)-f64::from(source.radius)-f64::from(victim.radius),
                        source, victim));
                let limits = actor.resident_fit(ship, |fit, _| {
                    let lock = fit.dogma.value(Key::Ship, ATTR_MAX_TARGET_RANGE);
                    let follow = modules.iter().map(|(module, _)| fit.dogma.value(Key::Module(*module), ATTR_MAX_RANGE))
                        .filter(|range| *range > 0.0).fold(lock, f64::min);
                    (lock, follow, modules.iter().map(|(module, effect)| {
                        let effect = registry::resolve(&sde, *effect).unwrap();
                        (*module, fit.dogma.value(Key::Module(*module),
                            effect.attribute(registry::EffectAttribute::Discharge).unwrap_or(ATTR_CAPACITOR_NEED)),
                            fit.dogma.value(Key::Module(*module),
                                effect.attribute(registry::EffectAttribute::Range).unwrap_or(ATTR_MAX_RANGE)))
                    }).collect::<Vec<_>>())
                }).expect("live combat source retains its real resident fit");
                let loaded = weapons.iter().map(|&module| (module, actor.loaded_effective(ship, module))).collect::<Vec<_>>();
                let empty = weapons.iter().copied().filter(|&module|
                    !active.contains(&module) && actor.loaded_empty_proof(ship, module)).collect::<Vec<_>>();
                (geometry, limits, loaded, empty, actor.pilot_ball(character).map(|ball| (ball.id, ball.char_id, ball.mode)),
                    actor.combat_health_scalars(ship), crate::services::combat::jamming::is_jammed(ship, actor.now_ms()))
            }).await.unwrap();
            assert_eq!(client.session.int("shipid"), Some(ship), "combat cannot continue from a replacement ship");
            let Some((gap, _, _)) = &snapshot.0 else { break };
            let transition = (stopped.clone(), locked);
            if !stopped.is_empty() && stopped_state.as_ref() != Some(&transition) {
                let active = crate::services::combat::active_modules();
                let active_ids: Vec<_> = loadout.support.iter().chain(&loadout.weapons)
                    .filter_map(|(module, _)| active.contains(module).then_some(*module)).collect();
                eprintln!("combat stopped target={target} ship={ship} gap/max-lock/follow={:?} targets={:?} active={active_ids:?} inactive={stopped:?} loaded={:?} pilot={:?} health={:?} jammed={}",
                    (gap, snapshot.1.0, snapshot.1.1), targeting_charges::targets_of(character),
                    snapshot.2, snapshot.4, snapshot.5, snapshot.6);
                crate::services::ship::beyonce::follow_ball(
                    &infinity_service::identity::Identity::from_session(&client.session),
                    &world, Some(system), target, (snapshot.1.1 * 0.5) as f32).await.unwrap();
            }
            stopped_state = Some(transition);
            if !snapshot.3.is_empty() { reload_weapons(client, &snapshot.3).await; }
            let capacitor = crate::services::combat::groups_health::capacitor_snapshot(
                &client.db, &world, system, ship).await.unwrap();
            let Some(capacitor) = capacitor else {
                // A subsequent actor turn, not the failed query's atomic authority.
                let source = world.with(system, move |actor| (
                    actor.ball(ship).map(|ball| (ball.id, ball.char_id, ball.mode)),
                    actor.pilot_ball(character).map(|ball| (ball.id, ball.char_id, ball.mode)),
                    actor.combat_phase(ship),
                    actor.combat_membership_generation(ship),
                    actor.persistent_generation(ship),
                    actor.combat_health_scalars(ship),
                )).await;
                panic!("live source capacitor absent system={system} ship={ship} character={character} target={target}; subsequent_actor_turn source_ball/pilot_ball/phase/combat_membership/persistent_generation/health={source:?}");
            };
            let mut available_cap = capacitor.level;
            if let Some((module, effect)) = repair_stopped {
                let need = snapshot.1.2.iter().find(|(id, _, _)| *id == module).unwrap().1;
                if crate::services::effects::lifecycle::activation_generation(module, character).is_none()
                    && available_cap >= need {
                    let name = client.sde.dogma.effect(effect).unwrap().name.clone().unwrap();
                    dogma(client, "Activate", &[Value::Int(module), Value::str(&name), Value::Int(ship), Value::Int(1000)]).await.unwrap();
                }
                // Reserve repair power even while its old generation retires.
                available_cap = (available_cap - need).max(0.0);
            }
            if !stopped.is_empty() && !locked && !snapshot.6
                && *gap < snapshot.1.0 {
                if !targeting_charges::lock_active_or_pending(character, target) {
                    if let Err(error) = dogma(client, "AddTarget", &[Value::Int(target)]).await {
                        if matches!(&error, CallError::User { msg, .. }
                            if msg == infinity_core::messages::MSG_TARGETING_ATTEMPT_CANCELLED)
                            && world.ball(system, target).await.is_none() { break; }
                        let range_refusal = if let CallError::User { msg, dict } = &error {
                            if msg == infinity_core::messages::MSG_CUSTOM_NOTIFY {
                                // Reconstruct only the canonical range refusal
                                // from fresh geometry and the current fitted limit.
                                let expected = world.with(system, move |actor| {
                                    let source = actor.sampled_ball(ship)?;
                                    let victim = actor.sampled_ball(target)?;
                                    let range = actor.resident_fit(ship, |fit, _|
                                        fit.dogma.value(Key::Ship, ATTR_MAX_TARGET_RANGE))?;
                                    let gap = (crate::space::dist(source.pos, victim.pos)
                                        - f64::from(source.radius) - f64::from(victim.radius)).max(0.0);
                                    (gap >= range).then(|| vec![("notify".into(), Value::unicode(
                                        infinity_core::messages::target_lock_range(
                                            crate::space::metres_to_km(gap), crate::space::metres_to_km(range))))])
                                }).await.flatten();
                                expected.as_ref() == Some(dict)
                            } else { false }
                        } else { false };
                        if range_refusal {
                            assert!(world.after(system, 100).await);
                            continue;
                        }
                        panic!("{error:?}");
                    }
                }
                // One accepted request owns the existing lock deadline. Never
                // resend an AddTarget while its normal completion is pending.
                tokio::time::timeout(Duration::from_secs(120), async {
                    while !targeting_charges::targets_of(character).contains(&target) {
                        if world.ball(system, target).await.is_none() { return; }
                        if !targeting_charges::lock_active_or_pending(character, target) { return; }
                        assert_combat_source(client, ship).await;
                        assert!(world.after(system, 100).await);
                    }
                }).await.expect("real replacement lock must complete within its existing lock budget");
            }
            if !snapshot.6 && targeting_charges::targets_of(character).contains(&target) {
                for &(module, effect) in &stopped {
                    if crate::services::combat::active_modules().contains(&module) { continue; }
                    if ids.contains(&module) && !snapshot.2.iter().any(|(id, loaded)| *id == module
                        && loaded.is_some_and(|(_, _, quantity, pending)| quantity > 0 && !pending)) { continue; }
                    let range = snapshot.1.2.iter().find(|(id, _, _)| *id == module).unwrap().2;
                    if range > 0.0 && *gap >= range { continue; }
                    let need = snapshot.1.2.iter().find(|(id, _, _)| *id == module).unwrap().1;
                    if need > 0.0 && available_cap < need { continue; }
                    assert_combat_source(client, ship).await;
                    if ids.contains(&module) && !world.with(system, move |actor| actor.loaded_effective(ship, module))
                        .await.flatten().is_some_and(|(_, _, quantity, pending)| quantity > 0 && !pending) {
                        continue;
                    }
                    let name = client.sde.dogma.effect(effect).unwrap().name.clone().unwrap();
                    if let Err(error) = dogma(client, "Activate", &[Value::Int(module), Value::str(&name), Value::Int(target), Value::Int(100)]).await {
                        if departed_target(client, target, &error).await { break; }
                        if projected_unavailable(client, module, effect, target, &error).await { continue; }
                        if ids.contains(&module)
                            && matches!(&error, CallError::User { msg, .. } if msg == infinity_core::messages::MSG_NO_CHARGES)
                            && world.with(system, move |actor| actor.loaded_effective(ship, module))
                                .await.flatten().is_none_or(|(_, _, quantity, pending)| quantity <= 0 || pending) {
                            continue;
                        }
                        panic!("{error:?}");
                    }
                    if need > 0.0 { available_cap = (available_cap - need).max(0.0); }
                }
            }
            assert!(world.after(system, 100).await);
        }
    }).await;
    stop_loadout(client, loadout, &names).await;
    death.expect("real player weapon cycles must kill the response NPC");
}
