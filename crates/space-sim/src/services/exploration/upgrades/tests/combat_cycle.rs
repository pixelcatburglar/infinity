//! Real player turret activations against an actually spawned upgrade NPC.
//! Initial fittings use published SDE weapons, ammunition and prerequisite
//! skills. The scene proves real damage, not a GM kill or an entire site clear.
use super::*;
use crate::services::{effects::registry::{self, EffectAttribute}, fit::Fit,
    tests::fixture::combat::{Loadout, start_loadout, stop_loadout}};
use infinity_dogma::Key;


pub(super) async fn exercise(client: &mut Client, site_id: i64, loadout: &Loadout) {
    let module = *loadout.weapons.first().expect("combat loadout weapons");
    let site = state().sites[&site_id].clone();
    let target = site.npcs.as_ref().and_then(|npcs| npcs.first()).copied().expect("real layout hostile NPC");
    let world = client.world.clone();
    let ship = client.session.int("shipid").unwrap();
    let owner = client.session.int("charid").unwrap();
    let victim = world.ball(site.system, target).await.expect("spawned hostile is present");
    let radius = world.ball(site.system, ship).await.unwrap().radius;
    super::park(&world, site.system, ship,
        [victim.pos[0] + f64::from(victim.radius + radius) + 100.0, victim.pos[1], victim.pos[2]]).await;
    let before = world.with(site.system, move |actor| actor.combat_health_scalars(target)).await.flatten().unwrap();
    let fit = Fit::load_in_space(&client.db, &world, site.system, owner, ship).await.unwrap();
    let effect = registry::resolve(&client.sde, module.1).unwrap();
    let duration_ms = fit.dogma.value(Key::Module(module.0), effect.attribute(EffectAttribute::Duration).unwrap());
    assert!(duration_ms.is_finite() && duration_ms > 0.0 && duration_ms <= 30_000.0);
    weapon_snapshot(client, site.system, ship, target, module, "before").await;
    let names = start_loadout(client, loadout, target, 10).await;
    let damage = tokio::time::timeout(Duration::from_secs(90), async {
        loop {
            let current = world.with(site.system, move |actor| actor.combat_health_scalars(target)).await.flatten()
                .expect("the damage-observation target must remain present until its real HP change is observed");
            if current.1[0] < before.1[0] || current.1[1] > before.1[1] || current.1[2] > before.1[2] { break; }
            assert!(world.after(site.system, 100).await);
        }
    }).await;
    if damage.is_err() { weapon_snapshot(client, site.system, ship, target, module, "timeout").await; }
    // Stop through the real lifecycle even if the observation failed.
    stop_loadout(client, loadout, &names).await;
    damage.expect("a paid ordinary turret cycle must damage the spawned hostile");
}

// Read the same resident nodes and sampled geometry as the actual turret path.
async fn weapon_snapshot(client: &Client, system: i64, ship: i64, target: i64, module: (i64, i32), phase: &str) {
    use infinity_core::consts::dogma::{ATTR_MAX_RANGE, ATTR_FALLOFF, ATTR_TRACKING_SPEED, ATTR_OPTIMAL_SIG_RADIUS,
        ATTR_DAMAGE_MULTIPLIER, ATTR_EM_DAMAGE, ATTR_THERMAL_DAMAGE, ATTR_KINETIC_DAMAGE, ATTR_EXPLOSIVE_DAMAGE,
        ATTR_DISALLOW_REPEATING_ACTIVATION, ATTR_MAX_VELOCITY};
    use crate::services::{combat, effects::weapons};
    let sde = client.sde.clone();
    let disallow_repeat = sde.dogma.effect(module.1).map(|effect| effect.disallow_auto_repeat);
    let owner = client.session.int("charid").unwrap();
    let capacitor = combat::groups_health::capacitor_snapshot(&client.db, &client.world, system, ship).await
        .expect("diagnostic capacitor snapshot").map(|snapshot| (snapshot.capacity, snapshot.level));
    let snapshot = client.world.with(system, move |actor| {
        let fitted = actor.with_combat_fit(ship, |fit, _, _| {
            let parameters = (fit.dogma.value(Key::Module(module.0), ATTR_MAX_RANGE),
                fit.dogma.value(Key::Module(module.0), ATTR_FALLOFF),
                fit.dogma.value(Key::Module(module.0), ATTR_TRACKING_SPEED),
                fit.dogma.value(Key::Module(module.0), ATTR_OPTIMAL_SIG_RADIUS));
            let charge = [ATTR_EM_DAMAGE, ATTR_THERMAL_DAMAGE, ATTR_KINETIC_DAMAGE, ATTR_EXPLOSIVE_DAMAGE]
                .map(|attribute| fit.dogma.value(Key::Charge(module.0), attribute));
            let multiplier = fit.dogma.value(Key::Module(module.0), ATTR_DAMAGE_MULTIPLIER);
            (fit.dogma.source_type(Key::Charge(module.0)), charge, multiplier, charge.map(|value| value * multiplier.max(0.0)),
                parameters, fit.dogma.module_state(module.0))
        });
        let repeat_attribute = actor.with_combat_fit(ship, |fit, _, _|
            fit.dogma.value(Key::Module(module.0), ATTR_DISALLOW_REPEATING_ACTIVATION));
        let target_velocity = actor.with_combat_fit(target, |fit, key, _| fit.dogma.value(key, ATTR_MAX_VELOCITY));
        let geometry = actor.sampled_ball(ship).zip(actor.sampled_ball(target)).map(|(source, victim)| {
            let chance = fitted.as_ref().map(|(_, _, _, _, (optimal, falloff, tracking, signature), _)|
                weapons::turret_chance(&source, &victim, *optimal, *falloff, *tracking, *signature, weapons::target_signature(&sde, &victim)));
            ((source.type_id, source.pos, source.vel, source.radius, source.mode, source.max_vel),
                (victim.type_id, victim.pos, victim.vel, victim.radius, victim.mode, victim.max_vel),
                sde.types.attribute(victim.type_id, ATTR_MAX_VELOCITY), target_velocity,
                weapons::turret_geometry(&source, &victim), chance)
        });
        (fitted, actor.loaded_effective(ship, module.0), geometry, actor.combat_health_scalars(target),
            actor.combat_membership_generation(ship), actor.combat_membership_generation(target), repeat_attribute)
    }).await;
    eprintln!("turret {phase}: module/effect={module:?} active={} effectDisallowRepeat={disallow_repeat:?} capCapacity/level={capacitor:?} locked={} resident/loaded/geometry/HP/memberships/moduleDisallowRepeat={snapshot:?}",
        combat::active_modules().contains(&module.0), combat::targeting_charges::targets_of(owner).contains(&target));
}

