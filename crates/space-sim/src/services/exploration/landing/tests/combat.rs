//! Real exploration completion through published drone weapons, legal hull capacity,
//! target locks and actor-owned combat cycles. No combat attribute overrides or
//! direct damage calls stand in for successful player kills.
//! Bounded first-engagement/timeout observations read resident state only;
//! private drone cycle deadlines and NPC brain/shot inputs remain unknown.
use super::*;
use crate::services::exploration::landing::{arrive, tests::{fixture, install_pilot, warp, park, cleanup, site_completions}};
use crate::services::drones::tests::fixture::Fixture;
use crate::lua::content::exploration_dungeons as model;
use std::time::Duration;
use crate::services::drones::tests::{fixture::train_drone, resources::delegation, weapon_admission};
use infinity_core::consts::dogma::{ATTR_DRONE_BANDWIDTH, ATTR_DRONE_BANDWIDTH_USED, ATTR_DRONE_CAPACITY,
    ATTR_MAX_ACTIVE_DRONES, ATTR_SHIELD_CAPACITY, ATTR_ARMOR_HP, ATTR_STRUCTURE_HP};
use infinity_dogma::Key;

/// Collisions in this test process use bounding spheres, not the native model
/// shapes. Choose a complete published scene whose possible birth volumes do
/// not penetrate its static spheres; never move or resize authored objects.
fn sphere_births_clear(f: &Fixture, site: &Site, definition: &model::Site) -> bool {
    for wave in &definition.waves {
        let batch = wave.placement.as_ref().map(|placement| placement.offset(site.id, &wave.key)).unwrap_or([0.0; 3]);
        for spawn in &wave.spawns {
            let centre = std::array::from_fn(|axis| spawn.offset[axis] + batch[axis]);
            for choice in &spawn.candidates {
                let radius = f.sde.types.get(choice.type_id).unwrap().radius.unwrap_or(50.0);
                let reach = choice.distance.unwrap_or(spawn.distance)[1].max(choice.minimum_distance)
                    * (1.0 + spawn.vertical * spawn.vertical).sqrt() + radius;
                for object in definition.rooms.iter().flat_map(|room|
                    room.objects.iter().chain(room.gates.iter().map(|gate| &gate.object))) {
                    let static_reach = object.distribution.as_ref().map_or(object.radius, |distribution| {
                        let type_radius = distribution.selections.iter().flat_map(|selection| &selection.candidates)
                            .filter_map(|type_id| f.sde.types.get(*type_id).and_then(|ty| ty.radius))
                            .fold(object.radius, f64::max);
                        distribution.distance[1] * (1.0 + distribution.vertical * distribution.vertical).sqrt()
                            + distribution.radius_limits[1].max(type_radius)
                    });
                    if dist(centre, object.offset) <= reach + static_reach {
                        eprintln!("sphere fixture rejection dungeon={} npc_type={} static_object={} centre_gap={} required_clearance={}",
                            definition.id, choice.type_id, object.id, dist(centre, object.offset), reach + static_reach);
                        return false;
                    }
                }
            }
        }
    }
    true
}
fn small_site(f: &Fixture, site_id: i64) -> Site {
    let info = system_info(&f.sde, f.system).unwrap();
    let mut taken = system_sites(f.system).into_iter().map(|site| site.target).collect();
    let template = combat_site(site_id, &f.sde, f.system, &info, Kind::Anomaly, &mut taken).unwrap().expect("legal high-security combat generation");
    let faction = template.faction.unwrap();
    f.sde.dungeons.iter().filter(|dungeon| combat_candidate(dungeon,
        dungeon.name_id.and_then(|name| f.sde.localization.english(name)), faction, (1, 2), false, false)).filter_map(|dungeon| {
        let mut site = template.clone();
        site.dungeon_id = Some(dungeon.id);
        site.name_id = dungeon.name_id;
        site.difficulty = dungeon.difficulty.unwrap_or(1);
        dungeons::bind_new(&mut site).unwrap();
        let definition = dungeons::definition(&site).unwrap();
        let count: usize = definition.waves.iter().map(|wave| wave.spawns.len()).sum();
        eprintln!("combat fixture candidate system={} faction={} dungeon={} rooms={} required_spawns={count}", f.system, faction, dungeon.id, definition.rooms.len());
        if definition.completion != model::Completion::Encounters || definition.rooms.len() != 1 || count == 0
            || !definition.waves.iter().any(|wave| wave.chance == 1.0 && !wave.spawns.is_empty())
            || definition.waves.iter().any(|wave| wave.room != definition.entry
                || !matches!(wave.trigger, model::Trigger::Room | model::Trigger::Cleared | model::Trigger::BattleshipsDestroyed)) {
            return None;
        }
        if !sphere_births_clear(f, &site, &definition) { return None; }
        let mut health = 0.0_f64;
        for spawn in definition.waves.iter().flat_map(|wave| &wave.spawns) {
            let maximum = spawn.candidates.iter().map(|choice| {
                let ty = f.sde.types.get(choice.type_id).unwrap();
                [ATTR_SHIELD_CAPACITY, ATTR_ARMOR_HP, ATTR_STRUCTURE_HP].iter()
                    .map(|attribute| ty.attribute(*attribute).unwrap_or(0.0)).sum::<f64>()
            }).fold(0.0_f64, f64::max);
            health += maximum;
        }
        Some((site, health))
    }).min_by(|left, right| left.1.total_cmp(&right.1)).map(|(site, health)| {
        eprintln!("selected complete combat fixture dungeon={:?} total_required_hp={health}", site.dungeon_id);
        site
    }).expect("published high-security single-room encounter from the complete legal candidate set")
}

async fn publish_site(f: &Fixture) -> Site {
    let site_id = infinity_storage::dao::exploration::next_site_id(&f.db).await.unwrap();
    let site = small_site(f, site_id);
    save_site(&f.db, &site).await.unwrap();
    state().sites.insert(site.id, site.clone());
    dungeons::install_regions(&f.world, &site).await.unwrap();
    site
}

async fn observe_engagement(f: &Fixture, drones: &[i64], npcs: &[i64], target: Option<i64>, stage: &'static str) {
    use crate::services::effects::{parameters::{capture_source, SourceInputs}, registry};
    use infinity_core::consts::dogma::{ATTR_MAX_VELOCITY, ATTR_MASS, ATTR_AGILITY,
        ATTR_SCAN_RESOLUTION, ATTR_MAX_TARGET_RANGE, ATTR_SIGNATURE_RADIUS};
    let (ship, owner, drones, npcs) = (f.ship, f.owner, drones.to_vec(), npcs.to_vec());
    let observed = f.world.with(f.system, move |actor| {
        eprintln!("combat observation stage={stage} owner={owner} ship={ship} commanded_target={target:?} drones={drones:?} actual_npcs={npcs:?}; HP=(max, [shield_remaining, armor_damage, hull_damage]); private drone locked/lock_at/cycle_at/end_at/active_phase, NPC brain/shot inputs and capacity/refusal counters=unknown; Full admission refusal is not a fired miss");
        for id in drones.iter().chain(std::iter::once(&ship)).chain(npcs.iter()).copied() {
            let ball = actor.sampled_ball(id);
            eprintln!("combat entity stage={stage} id={id} identity(type,owner,corp,alliance,char)={:?} sampled(pos,vel)={:?} motion(mode,follow,range,max_vel,mass,agility,speed_fraction,radius,signature)={:?} hp={:?} combat_phase={:?}",
                ball.as_ref().map(|b| (b.type_id, b.owner_id, b.corp_id, b.alliance_id, b.char_id)),
                ball.as_ref().map(|b| (b.pos, b.vel)),
                ball.as_ref().map(|b| (b.mode, b.follow_id, b.follow_range, b.max_vel, b.mass, b.agility, b.speed_fraction, b.radius, b.signature_radius)),
                actor.combat_health_scalars(id), actor.combat_phase(id));
            let drone = actor.drone_snapshot(id);
            if let Some(d) = &drone {
                let spec = &d.record.spec;
                eprintln!("combat drone stage={stage} id={id} order_target_state_generation={:?} control(owner,controller,controller_owner,epoch,membership)={:?} spec(type,bandwidth,scan,control,max_target,optimal,orbit,duration,effect)={:?}",
                    (d.record.order, d.record.target, d.record.state, d.record.order_generation),
                    (d.control.owner, d.control.controller, d.control.controller_owner, d.control.control_epoch, d.control.membership),
                    (spec.type_id, spec.bandwidth, spec.scan_resolution, spec.control_range, spec.max_target_range, spec.optimal_range, spec.orbit_range, spec.duration_ms, spec.effect_id));
                let geometry = ball.as_ref().zip(d.record.target.and_then(|id| actor.sampled_ball(id))).map(|(source, victim)| {
                    let centre = dist(source.pos, victim.pos);
                    let surface = centre - f64::from(source.radius) - f64::from(victim.radius);
                    let controller_centre = d.control.controller.and_then(|id| actor.sampled_ball(id))
                        .map(|controller| dist(controller.pos, victim.pos));
                    (centre, surface, controller_centre, surface <= spec.optimal_range.max(0.0),
                        spec.max_target_range == 0.0 || centre <= spec.max_target_range,
                        controller_centre.map(|gap| gap <= spec.control_range))
                });
                eprintln!("combat drone geometry stage={stage} id={id} target_centre_surface_controller_centre_within_optimal_within_lock_within_control={geometry:?}; queue action range uses optimal only, not falloff; max_target_range=0 means no drone-local limit");
            }
            // resident_fit is read-only; with_combat_fit would also publish expiries.
            let resident = actor.resident_fit(id, |fit, membership| {
                let key = if drone.is_some() { Key::Drone(id) } else { Key::Ship };
                let attrs = [ATTR_MAX_VELOCITY, ATTR_MASS, ATTR_AGILITY, ATTR_SCAN_RESOLUTION,
                    ATTR_MAX_TARGET_RANGE, ATTR_SIGNATURE_RADIUS].map(|attr| (attr, fit.dogma.value(key, attr)));
                let weapon = drone.as_ref().and_then(|d| {
                    let effect = registry::resolve(fit.dogma.sde(), d.record.spec.effect_id?)?;
                    Some(match capture_source(fit, key, &effect, d.record.spec.duration_ms) {
                        Ok(SourceInputs::Turret(inputs)) => Ok((inputs.parameters, inputs.raw)),
                        Ok(_) => Err("non-turret source inputs"),
                        Err(_) => Err("source capture refused"),
                    })
                });
                (membership, attrs, weapon)
            });
            eprintln!("combat resident stage={stage} id={id} membership_navigation_lock_attributes_turret(optimal,falloff,tracking,opt_sig,raw)={resident:?}; missing weapon packet=unknown");
        }
    }).await;
    eprintln!("combat observation stage={stage} actor_available={}", observed.is_some());
}

async fn drone_clear(f: &mut Fixture, site: &Site, drones: &[i64], despawn_one: bool) {
    let _scene = warp(f, site).await;
    let diagnostic_npcs = if !despawn_one {
        let materialized = state().sites.get(&site.id).cloned().expect("materialized combat site");
        eprintln!("materialized combat site identity(id,target,system,kind)={:?} geometry(pos,overlay,deviation)={:?} content(strength,ease,dungeon,name,archetype,faction,difficulty,version)={:?} occupants(npcs,in_space,containers,hacked)={:?} wormhole={:?}",
            (materialized.id, &materialized.target, materialized.system, materialized.kind),
            (materialized.pos, materialized.overlay_pos, materialized.deviation),
            (materialized.strength_attr, materialized.ease, materialized.dungeon_id, materialized.name_id, materialized.archetype, materialized.faction, materialized.difficulty, &materialized.content_version),
            (&materialized.npcs, materialized.in_space, &materialized.containers, &materialized.hacked),
            materialized.wormhole.as_ref().map(|w| (w.type_id, w.dest_system, w.dest_class, w.other, w.born, w.life_minutes, w.mass_max, w.mass_used, w.jump_mass, w.nebula)));
        eprintln!("materialized combat run loading={} instantiated={} active_rooms={:?} started={:?} cleared={:?} countdowns={:?} response_ids={:?} scenery_ids={:?} gates={:?} replacing={} killed={:?} encounter_failed={}",
            materialized.run.loading, materialized.run.instantiated, materialized.run.active_rooms,
            materialized.run.started, materialized.run.cleared, materialized.run.countdowns,
            materialized.run.responses.keys().collect::<Vec<_>>(),
            materialized.run.scenery.iter().map(|b| (b.id, b.type_id)).collect::<Vec<_>>(),
            materialized.run.gates, materialized.run.replacing, materialized.run.killed, materialized.run.encounter_failed);
        let npcs = materialized.npcs.unwrap_or_default();
        let ids = npcs.clone();
        f.world.with(f.system, move |actor| {
            for id in ids {
                eprintln!("materialized actual NPC id={id} identity(type,owner,corp,alliance,char)={:?}",
                    actor.sampled_ball(id).map(|b| (b.type_id, b.owner_id, b.corp_id, b.alliance_id, b.char_id)));
            }
        }).await;
        npcs
    } else { Vec::new() };
    for &drone in drones { weapon_admission::launch(f, drone).await.unwrap(); }
    let mut removed = false;
    let mut first_engagement = false;
    let mut commanded_target = None;
    let clear = tokio::time::timeout(Duration::from_secs(300), async {
        loop {
            let snapshot = state().sites.get(&site.id).cloned().expect("site remains during combat");
            let definition = dungeons::definition(&snapshot).unwrap();
            if definition.waves.iter().all(|wave| snapshot.run.cleared.contains(&wave.key)) { break; }
            let roster = snapshot.npcs.unwrap_or_default();
            let live = f.world.with(f.system, move |actor|
                roster.into_iter().filter(|id| actor.is_npc(*id)).collect::<Vec<_>>()).await.unwrap();
            for npc in live {
                if despawn_one && !removed {
                    f.world.remove_ball(f.system, npc).await.unwrap();
                    removed = true;
                    continue;
                }
                let target = f.world.ball(f.system, npc).await.expect("required NPC");
                park(f, [target.pos[0] + 5_000.0, target.pos[1], target.pos[2]]).await;
                let owner = f.owner;
                delegation::lock(f, owner, npc).await.unwrap();
                let args = [Value::list(drones.iter().copied().map(Value::Int)), Value::Int(npc)];
                assert_eq!(f.call("entity", "CmdEngage", &args).await.unwrap(), Value::Dict(vec![]));
                commanded_target = Some(npc);
                if !despawn_one && !first_engagement {
                    first_engagement = true;
                    observe_engagement(f, drones, &diagnostic_npcs, commanded_target, "first-engage").await;
                }
                while f.world.ball(f.system, npc).await.is_some() {
                    assert!(f.world.ball(f.system, f.ship).await.is_some(), "legal combat hull survives the small anomaly");
                    for &drone in drones { assert!(f.world.ball(f.system, drone).await.is_some(), "combat drone survives its real engagement"); }
                    assert!(f.world.after(f.system, 100).await);
                }
            }
            assert!(f.world.after(f.system, 100).await);
        }
    }).await;
    if clear.is_err() && !despawn_one {
        observe_engagement(f, drones, &diagnostic_npcs, commanded_target, "300s-timeout").await;
    }
    clear.expect("ordinary drone weapon cycles clear the small published anomaly");
    assert_eq!(removed, despawn_one);
    assert_eq!(f.call("entity", "CmdReturnBay", &[Value::list(drones.iter().copied().map(Value::Int))]).await.unwrap(), Value::Dict(vec![]));
    tokio::time::timeout(Duration::from_secs(60), async {
        loop {
            let mut returning = false;
            for &drone in drones { returning |= f.world.ball(f.system, drone).await.is_some(); }
            if !returning { break; }
            assert!(f.world.after(f.system, 100).await);
        }
    }).await.expect("real drone return before the next warp");
}

#[tokio::test]
#[ignore = "real converted mod, dedicated SDE database; run this exact test in its own process"]
async fn legal_drone_cycles_complete_site_once_but_required_despawn_does_not() {
    // Install before fixture()'s subscriber so real weapon sample/refusal TRACE
    // events are retained in this exact, single-process diagnostic.
    static LOGGING: std::sync::LazyLock<()> = std::sync::LazyLock::new(|| {
        tracing_subscriber::fmt()
            .with_env_filter("infinity_server=info,infinity_server::space::unload=debug,infinity_server::services::effects::weapons=trace,infinity_server::services::drones::worker=warn,infinity_server::services::combat::capacity=warn")
            .with_test_writer().try_init().expect("exact combat diagnostic must install weapon subscriber");
    });
    std::sync::LazyLock::force(&LOGGING);
    let (bootstrap, root) = fixture().await;
    let mut hulls = bootstrap.sde.types.iter().filter(|ty| ty.published == Some(true) && ty.name.as_deref() == Some("Dominix"));
    let hull_type = hulls.next().expect("published Dominix combat hull").type_id;
    assert!(hulls.next().is_none(), "SDE combat hull name is unique");
    drop(hulls);
    bootstrap.cleanup().await;
    let mut f = Fixture::real_system_with_ship_type(hull_type).await;
    let stationary = f.world.remove_ball(f.system, f.ship).await.unwrap();
    install_pilot(&f, stationary.pos).await;
    ensure_loaded(&f.db, &f.world, f.system).await.unwrap();
    let baseline = system_sites(f.system).into_iter().map(|site| site.id).collect();
    assert_eq!(crate::services::dispatch(&mut f.client, &Call { request: None,
        service: "crimewatch", method: "SetSafetyLevel", args: &[Value::Int(2)],
        kwargs: &Value::Dict(Vec::new()), bound: true, bind_params: None,
    }).await.unwrap(), Value::None);
    let result = crate::tests::catch_scenario(async {
        let hull = f.world.ball(f.system, f.ship).await.unwrap().type_id;
        let hull = f.sde.types.get(hull).unwrap();
        let ty = weapon_admission::drone_types(&f).find(|id|
            f.sde.types.get(*id).unwrap().name.as_deref() == Some("Warrior II"))
            .expect("published Warrior II uses the real light turret-drone path");
        let mut required = std::collections::BTreeMap::<i32, i32>::new();
        let mut pending = vec![hull.type_id, ty];
        // Fast, small-signature frigates are legal candidates in this whole scene.
        // Train real light-drone support rather than relying on one random roster.
        for name in ["Drones", "Light Drone Operation", "Minmatar Drone Specialization",
            "Drone Interfacing", "Drone Navigation", "Drone Sharpshooting", "Drone Durability",
            "Drone Avionics", "Advanced Drone Avionics", "Gallente Battleship"] {
            let skill = f.sde.types.iter().find(|skill| skill.published == Some(true)
                && skill.category_id == Some(infinity_core::consts::CATEGORY_SKILL)
                && skill.name.as_deref() == Some(name)).expect("published combat drone support skill").type_id;
            required.insert(skill, 5);
            pending.push(skill);
        }
        while let Some(type_id) = pending.pop() {
            for (skill, level) in infinity_social::skills::requirements::requirements(&f.sde, type_id) {
                let current = required.entry(skill).or_default();
                if *current < level { *current = level; pending.push(skill); }
            }
        }
        eprintln!("legal combat hull={} drone={} prerequisite_closure={required:?}", hull.type_id, ty);
        let owner = f.owner;
        train_drone(&f.db, &f.sde, &f.world, f.owner, ty).await;
        crate::services::skills::gm::apply(&mut f.client, owner,
            infinity_social::skills::gm::Change::Set(required.into_iter().collect())).await.unwrap();
        let fit = crate::services::fit::Fit::load(&f.db, f.sde.clone(), f.owner, f.ship).await.unwrap();
        let drone = f.sde.types.get(ty).unwrap();
        let count = (fit.dogma.value(Key::Char, ATTR_MAX_ACTIVE_DRONES)
            .min(fit.dogma.value(Key::Ship, ATTR_DRONE_BANDWIDTH) / drone.attribute(ATTR_DRONE_BANDWIDTH_USED).unwrap())
            .min(fit.dogma.value(Key::Ship, ATTR_DRONE_CAPACITY) / drone.volume.unwrap())).floor() as usize;
        assert!(count > 0);
        let stats = crate::services::combat::groups_health::ShipStats::from_fit(&fit.dogma, Key::Ship);
        use infinity_core::consts::dogma::{ATTR_CPU_LOAD, ATTR_CPU_OUTPUT, ATTR_POWER_LOAD, ATTR_POWER_OUTPUT};
        eprintln!("legal combat fit hull={} drone={ty} count={count} stats={stats:?} active_limit={} bay={} bandwidth={} cpu={}/{} power={}/{}; no active tank or capacitor consumer",
            hull.type_id, fit.dogma.value(Key::Char, ATTR_MAX_ACTIVE_DRONES),
            fit.dogma.value(Key::Ship, ATTR_DRONE_CAPACITY), fit.dogma.value(Key::Ship, ATTR_DRONE_BANDWIDTH),
            fit.dogma.value(Key::Ship, ATTR_CPU_LOAD), fit.dogma.value(Key::Ship, ATTR_CPU_OUTPUT),
            fit.dogma.value(Key::Ship, ATTR_POWER_LOAD), fit.dogma.value(Key::Ship, ATTR_POWER_OUTPUT));
        assert_eq!(count, 5, "the lawful trained combat hull fields five real light drones");
        let mut drones = Vec::new();
        for _ in 0..count { drones.push(f.drone(ty, 1, true).await); }
        let success = publish_site(&f).await;
        drone_clear(&mut f, &success, &drones, false).await;
        tokio::time::timeout(Duration::from_secs(30), async {
            while site_completions(&f.db, success.id).await.is_empty() { assert!(f.world.after(f.system, 100).await); }
        }).await.expect("successful combat terminal transaction");
        arrive(&f.db, &f.world, f.account, f.system, success.id).await.unwrap();
        let completed = site_completions(&f.db, success.id).await;
        eprintln!("actual combat site terminal owner={} site={} events={completed:?}", f.owner, success.id);
        assert_eq!(completed.len(), 1);
        assert!(matches!(&completed[0], crate::lua::events::GameEvent::ExplorationSiteCompleted {
            participants, kind: infinity_service::facts::SiteKind::Combat, ..
        } if participants == &vec![f.owner]), "actual site terminal must retain the real controlling character: owner={} site={} events={completed:?}", f.owner, success.id);
        let removed = publish_site(&f).await;
        drone_clear(&mut f, &removed, &drones, true).await;
        assert!(site_completions(&f.db, removed.id).await.is_empty(),
            "a removed mandatory NPC is never a successful weapon kill");
    }).await;
    cleanup(&f, f.system, &baseline).await;
    f.cleanup().await;
    std::fs::remove_dir_all(root).unwrap();
    result.unwrap();
}
