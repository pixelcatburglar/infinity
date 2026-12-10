//! One real cruiser assault-missile fitting and its pre-fire combat budget.
//! Uses the ordinary fitting/prerequisite checks and current resident dogma.
//! No damage, cycle, target health or missile-application override is installed.
use super::Fixture;
use crate::services::{tests::fixture::combat as equipment, fit::Fit,
    effects::{self, EffectKind}, combat::ATTR_DAMAGE};
use infinity_core::consts::{FLAG_CARGO, dogma::*};
use infinity_dogma::Key;
use infinity_service::call::{CallError, db_err};
use infinity_storage::{Executor, dao::{items, skills::training}};
use std::sync::Arc;

pub(super) const AMMUNITION: &str = "Caldari Navy Scourge Heavy Assault Missile";
const SKILLS: &[&str] = &["CPU Management", "Power Grid Management", "Weapon Upgrades", "Advanced Weapon Upgrades",
    "Missile Launcher Operation", "Heavy Assault Missiles", "Heavy Assault Missile Specialization", "Rapid Launch",
    "Warhead Upgrades", "Missile Bombardment", "Missile Projection", "Target Navigation Prediction", "Guided Missile Precision",
    "Caldari Cruiser", "Signature Focusing", "Signature Analysis", "Long Range Targeting",
    "Shield Upgrades", "Shield Management", "Shield Operation", "Navigation", "Afterburner",
    "High Speed Maneuvering", "Acceleration Control", "Fuel Conservation"];

pub(in crate::services::sovereignty::tests::integration) async fn fit(
    ex: &(impl Executor + ?Sized), sde: &Arc<infinity_sde::Sde>, owner: i64, ship: i64) -> Result<equipment::Loadout, CallError> {
    let launcher = equipment::named(sde, "Heavy Assault Missile Launcher II");
    let ammunition = equipment::named(sde, AMMUNITION);
    let control = equipment::named(sde, "Caldari Navy Ballistic Control System");
    assert!(crate::services::combat::targeting_charges::compatible_charge(sde, launcher, ammunition));
    train(ex, sde, owner).await?;
    let volume = sde.types.get(ammunition).unwrap().volume.unwrap();
    let data = sde.types.get(launcher).unwrap();
    let magazine = (data.capacity.unwrap_or(0.0).max(data.attribute(ATTR_CAPACITY).unwrap_or(0.0)) / volume + 1e-6).floor() as i64;
    assert!(magazine > 0);
    let effect = data.effects().iter().find(|row|
        matches!(effects::registry::kind(sde, row.effect_id), Some(EffectKind::Missile))).unwrap().effect_id;
    let mut loadout = equipment::Loadout { weapons: Vec::new(), support: Vec::new() };
    // All six cruiser launcher hardpoints use the normal fitting validator.
    for _ in 0..6 {
        let module = equipment::equip_type(ex, sde, owner, ship, None, launcher, &[ammunition, control]).await?;
        let flag = items::fit::modules(ex, ship).await.map_err(db_err)?.into_iter().find(|row| row.item_id == module).unwrap().flag_id;
        assert!(items::combat::apply_loads(ex, ship, &[(module, flag, ammunition, magazine, 0, None)]).await.map_err(db_err)?);
        loadout.weapons.push((module, effect));
    }
    for name in ["Federation Navy Stasis Webifier", "Federation Navy Stasis Webifier", "Target Painter I"] {
        let kind = equipment::named(sde, name);
        let module = equipment::equip_type(ex, sde, owner, ship, None, kind, &[]).await?;
        let effect = sde.types.get(kind).unwrap().effects().iter().find(|row|
            matches!(effects::registry::kind(sde, row.effect_id), Some(EffectKind::Projected { .. }))).unwrap().effect_id;
        loadout.support.push((module, effect));
    }
    for name in ["Caldari Navy Ballistic Control System", "Caldari Navy Ballistic Control System", "Caldari Navy Ballistic Control System",
        "Large Shield Extender I", "Large Shield Extender I", "50MN Quad LiF Restrained Microwarpdrive",
        "Medium Core Defense Field Extender II", "Medium Core Defense Field Extender II", "Medium Core Defense Field Extender II"] {
        equipment::equip_type(ex, sde, owner, ship, None, equipment::named(sde, name), &[]).await?;
    }
    let loaded = Fit::load(ex, sde.clone(), owner, ship).await?;
    assert!(loaded.dogma.value(Key::Ship, ATTR_CPU_LOAD) <= loaded.dogma.value(Key::Ship, ATTR_CPU_OUTPUT));
    assert!(loaded.dogma.value(Key::Ship, ATTR_POWER_LOAD) <= loaded.dogma.value(Key::Ship, ATTR_POWER_OUTPUT));
    eprintln!("MTO initial passive fit ship={ship} shield_capacity={} signature_radius={}",
        loaded.dogma.value(Key::Ship, ATTR_SHIELD_CAPACITY),
        loaded.dogma.value(Key::Ship, ATTR_SIGNATURE_RADIUS));
    let cargo_rounds = 6000;
    assert!(cargo_rounds as f64 * volume <= loaded.dogma.value(Key::Ship, ATTR_CAPACITY));
    items::transfers::insert(ex, ammunition, owner, ship, FLAG_CARGO, cargo_rounds).await.map_err(db_err)?;
    Ok(loadout)
}

/// Reuse the initial committed fit; never refit or Board inside the timed scene.
pub(super) async fn current(f:&Fixture,pilot:usize)->equipment::Loadout {
    let mut loadout=equipment::Loadout{weapons:Vec::new(),support:Vec::new()};
    for module in items::fit::modules(&f.resources.db,f.ids.ships[pilot]).await.unwrap() {
        let data=f.resources.sde.types.get(module.type_id).unwrap();
        if let Some(effect)=data.effects().iter().find(|effect|
            matches!(effects::registry::kind(&f.resources.sde,effect.effect_id),Some(EffectKind::Missile))) {
            loadout.weapons.push((module.item_id,effect.effect_id));
        } else if let Some(effect)=data.effects().iter().find(|effect|
            matches!(effects::registry::kind(&f.resources.sde,effect.effect_id),Some(EffectKind::Projected{..}))) {
            loadout.support.push((module.item_id,effect.effect_id));
        }
    }
    assert_eq!((loadout.weapons.len(),loadout.support.len()),(6,3));
    loadout
}

/// Read the same live missile inputs and application formula used by fire. This
/// is an admission audit, not a promise that target motion/AI matches a bound.
pub(super) async fn audit(f: &Fixture, system: i64, ship: i64, target: i64, loadout: &equipment::Loadout) {
    let modules: Vec<_> = loadout.weapons.iter().map(|row| row.0).collect();
    let ammunition = equipment::named(&f.resources.sde, AMMUNITION);
    let launcher = f.resources.sde.types.get(equipment::named(&f.resources.sde, "Heavy Assault Missile Launcher II")).unwrap();
    let magazine = (launcher.capacity.unwrap_or(0.0).max(launcher.attribute(ATTR_CAPACITY).unwrap_or(0.0))
        / f.resources.sde.types.get(ammunition).unwrap().volume.unwrap()).floor();
    assert!(magazine > 0.0);
    let (target_type, health, resonance, signature, speed, gap, launchers, cpu, power) = f.resources.world.with(system, move |actor| {
        let condition = actor.combat_condition_snapshot(target)?.single()?.clone();
        let ball = actor.sampled_ball(target)?;
        let source = actor.sampled_ball(ship)?;
        let signature = actor.resident_fit(target, |fit, _| fit.dogma.value(Key::Ship, ATTR_SIGNATURE_RADIUS))?;
        let launchers = actor.resident_fit(ship, |fit, _| modules.iter().map(|id| {
            let key = Key::Charge(*id);
            (ATTR_DAMAGE.map(|attribute| fit.dogma.value(key, attribute) * fit.dogma.value(Key::Char, ATTR_MISSILE_DAMAGE_MULTIPLIER).max(0.0)),
                fit.dogma.value(Key::Module(*id), ATTR_RATE_OF_FIRE), fit.dogma.value(Key::Module(*id), ATTR_RELOAD_TIME),
                fit.dogma.value(key, ATTR_AOE_CLOUD_SIZE), fit.dogma.value(key, ATTR_AOE_VELOCITY),
                fit.dogma.value(key, ATTR_AOE_DAMAGE_REDUCTION_FACTOR), fit.dogma.value(key, ATTR_MAX_VELOCITY),
                fit.dogma.value(key, ATTR_EXPLOSION_DELAY), actor.loaded_effective(ship, *id))
        }).collect::<Vec<_>>())?;
        let (cpu, power) = actor.resident_fit(ship, |fit, _| (
            (fit.dogma.value(Key::Ship, ATTR_CPU_LOAD), fit.dogma.value(Key::Ship, ATTR_CPU_OUTPUT)),
            (fit.dogma.value(Key::Ship, ATTR_POWER_LOAD), fit.dogma.value(Key::Ship, ATTR_POWER_OUTPUT))))?;
        Some((ball.type_id, condition.stats.max, condition.stats.resonance, signature, crate::space::len(ball.vel),
            (crate::space::dist(source.pos, ball.pos)-f64::from(source.radius)-f64::from(ball.radius)).max(0.0), launchers, cpu, power))
    }).await.flatten().expect("live missile source and actual target dogma");
    assert!(cpu.0 <= cpu.1 && power.0 <= power.1, "real CPU and powergrid admit the complete selected cruiser fit");
    let mut damage = [0.0; 3];
    let mut supply = 0;
    let mut rounds_per_second = 0.0;
    for (raw, cycle, reload, cloud, velocity, drf, missile_speed, lifetime, loaded) in launchers {
        let (_, _, quantity, pending) = loaded.expect("real faction HAMs must be loaded");
        assert!(quantity > 0 && !pending && cycle > 0.0);
        assert!(gap < missile_speed * infinity_core::time::ms_to_seconds(lifetime), "real HAM flight range must reach the target");
        let application = effects::weapons::missile_applied(signature, speed, cloud, velocity, drf);
        assert!(application > 0.0 && application <= 1.0);
        let seconds = infinity_core::time::ms_to_seconds(cycle + reload / magazine);
        for layer in 0..3 { damage[layer] += raw.iter().zip(resonance[layer]).map(|(raw, resist)| raw * resist).sum::<f64>() * application / seconds; }
        supply += quantity;
        rounds_per_second += 1.0 / infinity_core::time::ms_to_seconds(cycle);
    }
    supply += items::loading::load_items(&f.resources.db, items::loading::ItemQuery::Location(ship)).await.unwrap().iter()
        .filter(|item| item.type_id == ammunition && item.flag_id == FLAG_CARGO).map(|item| item.quantity).sum::<i64>();
    let seconds: f64 = (0..3).map(|layer| if health[layer] == 0.0 { 0.0 } else { health[layer] / damage[layer] }).sum();
    let needed = (seconds * rounds_per_second).ceil() as i64;
    eprintln!("MTO real HAM audit target={target} type={target_type} cpu={cpu:?} power={power:?} max_health={health:?} resonance={resonance:?} signature={signature} speed={speed} range={gap} applied_sustained_dps={damage:?} static_seconds={seconds} total_ammunition={supply} needed={needed}");
    assert!(supply >= needed, "real magazines and cargo must cover the static target damage estimate");
    assert!(seconds.is_finite() && damage.iter().all(|value| *value > 0.0) && supply > 0,
        "reject a fit that cannot deal accepted damage through the actual target's resonances");
}

pub(super) async fn approach(f: &Fixture, client: &mut crate::client::Client, loadout: &equipment::Loadout, target: i64) {
    let system = client.session.int("solarsystemid").unwrap();
    let ship = client.session.int("shipid").unwrap();
    let modules: Vec<_> = loadout.support.iter().map(|row|row.0).collect();
    let range = f.resources.world.with(system, move |actor| actor.resident_fit(ship, |fit,_|
        modules.iter().map(|id|fit.dogma.value(Key::Module(*id),ATTR_MAX_RANGE))
            .filter(|range|*range>0.0).fold(f64::INFINITY,f64::min))).await.flatten().unwrap();
    assert!(range.is_finite() && range>0.0);
    super::super::native::call(client,"beyonce","CmdFollowBall",&[
        marshal::Value::Int(target),marshal::Value::Float(range*0.5)],true,None,&marshal::Value::None).await.unwrap();
    propulsion(client, true).await;
    tokio::time::timeout(std::time::Duration::from_secs(45),async {
        loop {
            if f.resources.world.with(system,move |actor| {
                let source=actor.sampled_ball(ship).unwrap();let victim=actor.sampled_ball(target).unwrap();
                crate::space::dist(source.pos,victim.pos)-f64::from(source.radius)-f64::from(victim.radius)<=range*0.9
            }).await.unwrap() {break;}
            assert!(f.resources.world.after(system,100).await);
        }
    }).await.expect("ordinary navigation must reach the fitted web/painter range");
    propulsion(client, false).await;
}

pub(super) async fn ready(client: &mut crate::client::Client, fit: &equipment::Loadout) {
    let system=client.session.int("solarsystemid").unwrap();
    let ship=client.session.int("shipid").unwrap();
    let ids:Vec<_>=fit.weapons.iter().map(|weapon|weapon.0).collect();
    while {
        let active=crate::services::combat::active_modules();
        fit.weapons.iter().chain(&fit.support).any(|module|active.contains(&module.0))
    } {assert!(client.world.after(system,100).await);}
    let modules=ids.clone();
    let empty_ids=client.world.with(system,move |actor|modules.into_iter().filter(|&id|
        actor.loaded_empty_proof(ship,id)).collect::<Vec<_>>()).await.unwrap();
    if !empty_ids.is_empty() {equipment::reload_weapons(client,&empty_ids).await;}
    tokio::time::timeout(std::time::Duration::from_secs(30),async {
        loop {
            let modules=ids.clone();
            if client.world.with(system,move |actor|modules.iter().all(|id|
                actor.loaded_effective(ship,*id).is_some_and(|(_,_,quantity,pending)|quantity>0&&!pending))).await.unwrap() {break;}
            assert!(client.world.after(system,100).await);
        }
    }).await.expect("ordinary LoadAmmo must finish its actual reload deadline using real cargo");
}

async fn train(ex: &(impl Executor + ?Sized), sde: &infinity_sde::Sde, owner: i64) -> Result<(), CallError> {
    for name in SKILLS {
        let skill = equipment::named(sde, name);
        let rank = infinity_social::skills::training::skill_type(sde, skill).rank;
        training::set_level(ex, owner, skill, 5, infinity_social::skills::formulas::sp_for_level(rank, 5)).await.map_err(db_err)?;
    }
    Ok(())
}

/// A real non-targeted module activation, never part of the offensive loadout.
pub(super) async fn propulsion(client: &mut crate::client::Client, active: bool) {
    let ship = client.session.int("shipid").unwrap();
    let kind = equipment::named(&client.sde, "50MN Quad LiF Restrained Microwarpdrive");
    let module = items::fit::modules(&client.db, ship).await.unwrap().into_iter()
        .find(|module| module.type_id == kind).expect("the real cruiser has its normally fitted MWD");
    let effect = client.sde.types.get(kind).unwrap().effects().iter().find(|effect|
        matches!(effects::registry::kind(&client.sde, effect.effect_id), Some(EffectKind::Propulsion))).unwrap().effect_id;
    let name = client.sde.dogma.effect(effect).unwrap().name.clone().unwrap();
    let running = crate::services::combat::active_modules().contains(&module.item_id);
    if active && !running {
        equipment::dogma(client, "Activate", &[marshal::Value::Int(module.item_id), marshal::Value::str(&name),
            marshal::Value::None, marshal::Value::Int(100)]).await.unwrap();
    } else if !active && running {
        equipment::dogma(client, "Deactivate", &[marshal::Value::Int(module.item_id), marshal::Value::str(&name)]).await.unwrap();
    }
}
