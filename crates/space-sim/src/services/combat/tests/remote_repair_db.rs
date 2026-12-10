//! Database-backed remote repair activation and guarded mutation regressions.
#[cfg(any(feature = "tests-combat", feature = "tests-effects"))]
use crate::services::fit::Fit;
#[cfg(any(feature = "tests-combat", feature = "tests-effects"))]
use infinity_core::time::{filetime_now};
use super::*;
#[cfg(feature = "tests-combat")]
use infinity_core::{
    consts::{CATEGORY_MODULE, CATEGORY_SHIP, dogma::EFFECT_MUTADAPTIVE_REMOTE_ARMOR_REPAIRER, dogma::EFFECT_REMOTE_ARMOR_REPAIRER, dogma::EFFECT_REMOTE_HULL_REPAIRER, dogma::EFFECT_REMOTE_SHIELD_BOOSTER},
};
use infinity_core::consts::FLAG_FITTING_FIRST;
#[cfg(feature = "tests-combat")]
use crate::{handshake::Login, services::effects::registry::{self, EffectAttribute}};
#[cfg(feature = "tests-combat")]
use infinity_config::Config;
#[cfg(feature = "tests-combat")]
use infinity_wire::conn::Conn;
use {infinity_storage::Error, crate::space::{WarpState, MODE_STOP}};

#[cfg(feature = "tests-combat")] mod ancillary;

#[cfg(any(feature = "tests-combat", feature = "tests-effects", feature = "tests-slash"))]
#[derive(Clone, Copy)]
pub(crate) struct Fixture { pub(crate) account: i64, pub(crate) source: i64, pub(crate) target: i64, pub(crate) ship: i64, pub(crate) victim: i64, pub(crate) module: i64 }

#[cfg(any(feature = "tests-combat", feature = "tests-effects", feature = "tests-slash"))]
pub(crate) async fn create(db: &Db, ship_type: i32, module_type: i32, system: i64) -> Result<Fixture, Error> {
    db.transaction(|tx, _: &mut ()| Box::pin(async move {
        let account = tx.query_one("INSERT INTO game.accounts (user_name, password_hash, role) VALUES ('remote-repair-fixture-' || nextval('game.accounts_user_id_seq')::text, $1, 0) RETURNING user_id", &[&&b"fixture"[..]]).await?.get("user_id");
        let source = tx.query_one("INSERT INTO game.characters (user_id, name, race_id, bloodline_id, gender_id, corporation_id) VALUES ($1, 'remote-repair-fixture-' || nextval('game.characters_character_id_seq')::text, 1, 1, 1, 1) RETURNING character_id", &[&account]).await?.get("character_id");
        let target = tx.query_one("INSERT INTO game.characters (user_id, name, race_id, bloodline_id, gender_id, corporation_id) VALUES ($1, 'remote-repair-fixture-' || nextval('game.characters_character_id_seq')::text, 1, 1, 1, 1) RETURNING character_id", &[&account]).await?.get("character_id");
        let ship = tx.query_one("INSERT INTO game.items (type_id, owner_id, location_id, flag_id, quantity, singleton, x, y, z) VALUES ($1, $2, $3, 0, 1, true, 0, 0, 0) RETURNING item_id", &[&ship_type, &source, &system]).await?.get("item_id");
        let victim = tx.query_one("INSERT INTO game.items (type_id, owner_id, location_id, flag_id, quantity, singleton, x, y, z) VALUES ($1, $2, $3, 0, 1, true, 0, 0, 0) RETURNING item_id", &[&ship_type, &target, &system]).await?.get("item_id");
        infinity_storage::dao::items::ship_assembly::begin_new(tx, &[ship, victim]).await?;
        let module = tx.query_one("INSERT INTO game.items (type_id, owner_id, location_id, flag_id, quantity, singleton, online) VALUES ($1, $2, $3, $4, 1, true, true) RETURNING item_id", &[&module_type, &source, &ship, &FLAG_FITTING_FIRST]).await?.get("item_id");
        tx.execute("UPDATE game.characters SET ship_id=$2, solar_system_id=$3, station_id=NULL WHERE character_id=$1", &[&source, &ship, &system]).await?;
        tx.execute("UPDATE game.characters SET ship_id=$2, solar_system_id=$3, station_id=NULL WHERE character_id=$1", &[&target, &victim, &system]).await?;
        Ok(Fixture { account, source, target, ship, victim, module })
    }), |f, ()| async move { Ok(f) }).await
}

#[cfg(any(feature = "tests-combat", feature = "tests-effects", feature = "tests-slash"))]
pub(crate) async fn cleanup(db: &Db, f: Fixture) -> Result<(), Error> {
    db.transaction(|tx, _: &mut ()| Box::pin(async move {
        tx.execute("DELETE FROM game.items WHERE item_id = $1 AND owner_id = $2 AND location_id = $3", &[&f.module, &f.source, &f.ship]).await?;
        tx.execute("DELETE FROM game.items WHERE item_id = ANY($1)", &[&&[f.ship, f.victim][..]]).await?;
        infinity_storage::dao::jobs::cancel(tx, &format!("{}:{}", infinity_social::skills::completion::KIND, f.source)).await?;
        tx.execute("DELETE FROM game.skill_history WHERE character_id=$1", &[&f.source]).await?;
        tx.execute("DELETE FROM game.skill_queue WHERE character_id=$1", &[&f.source]).await?;
        tx.execute("DELETE FROM game.skills WHERE character_id=$1", &[&f.source]).await?;
        tx.execute("DELETE FROM game.characters WHERE character_id = ANY($1) AND user_id = $2", &[&&[f.source, f.target][..], &f.account]).await?;
        tx.execute("DELETE FROM game.accounts WHERE user_id = $1", &[&f.account]).await?;
        Ok(())
    }), |(), ()| async move { Ok(()) }).await
}

#[cfg(any(feature = "tests-effects", feature = "tests-slash"))]
pub(crate) fn set_locked_target(pilot: i64, target: i64, locked: bool) {
    if locked {
        state().targets.entry(pilot).or_default().insert(target);
    } else {
        state().targets.remove(&pilot);
    }
}


#[cfg(any(feature = "tests-combat", feature = "tests-effects", feature = "tests-slash"))]
pub(crate) fn ball(id: i64, type_id: i32, pilot: i64) -> Ball {
    Ball { id, type_id, owner_id: pilot, corp_id: 1, alliance_id: -1, char_id: Some(pilot), signature_radius: None,
        mode: MODE_STOP, radius: 1.0, mass: 1e6, max_vel: 0.0, agility: 1.0, speed_fraction: 0.0,
        pos: [0.0; 3], vel: [0.0; 3], old_pos: [0.0; 3], old_vel: [0.0; 3], segment_acceleration: None,
        goto: [0.0; 3], follow_id: 0, follow_range: 0.0, free: false, global: false, massive: false, interactive: false,
        warp: WarpState::default(), last_ms: 0, interpolation_anchor_ms: 0, effect_stamp: 0,
        cloak: 0, cloak_until: 0, health: [1.0; 3], launcher: 0, slim: Vec::new() }
}

#[cfg(any(feature = "tests-combat", feature = "tests-effects"))]
pub(crate) async fn condition(world: &World, system: i64, ship: i64) -> Condition {
    world.with(system, move |s| s.combat_condition_snapshot(ship).unwrap().single().unwrap().clone()).await.unwrap()
}

#[cfg(any(feature = "tests-combat", feature = "tests-effects"))]
pub(crate) async fn install_half(world: &World, system: i64, ship: i64, fit: Fit) {
    let stats = ShipStats::from_fit(&fit.dogma, Key::Ship);
    world.with(system, move |s| {
        s.install_condition(ship, Condition {
            now: stats.max.map(|value| value * 0.5), stats,
            shield_at: filetime_now() + 60 * FILETIME_SECOND,
        }, fit);
    }).await.unwrap();
}

#[cfg(feature = "tests-effects")]
pub(crate) async fn install_pair(db: &Db, world: &World, system: i64, f: Fixture, ship_type: i32)
    -> [tokio::sync::mpsc::UnboundedReceiver<(String, Vec<Value>)>; 2]
{
    let (source_tx, source_rx) = tokio::sync::mpsc::unbounded_channel();
    let (target_tx, target_rx) = tokio::sync::mpsc::unbounded_channel();
    for (ship, pilot, tx) in [(f.ship, f.source, source_tx), (f.victim, f.target, target_tx)] {
        world.register_pilot(pilot, tx);
        world.add_ship(system, ball(ship, ship_type, pilot)).await.unwrap();
        let fit = Fit::load_in_space(db, world, system, pilot, ship).await.unwrap();
        install_half(world, system, ship, fit).await;
    }
    [source_rx, target_rx]
}

#[cfg(feature = "tests-effects")]
pub(crate) async fn remove_pair(world: &World, system: i64, f: Fixture) {
    for (ship, pilot) in [(f.ship, f.source), (f.victim, f.target)] {
        world.remove_ball(system, ship).await;
        world.unregister_pilot_generation(pilot, None);
        forget_ship(ship);
    }
}

#[cfg(any(feature = "tests-combat", feature = "tests-effects"))]
pub(crate) fn mutadaptive_types(sde: &infinity_sde::Sde) -> (i32, i32) {
    use infinity_core::consts::{CATEGORY_MODULE, CATEGORY_SHIP, dogma::*};
    let module = sde.types.iter().filter(|t| t.published == Some(true) && t.category_id == Some(CATEGORY_MODULE)
        && t.effects().iter().any(|e| e.effect_id == EFFECT_MUTADAPTIVE_REMOTE_ARMOR_REPAIRER))
        .min_by(|a, b| a.attribute(ATTR_POWER).unwrap().total_cmp(&b.attribute(ATTR_POWER).unwrap()))
        .expect("published mutadaptive module");
    let hull = sde.types.iter().filter(|t| t.published == Some(true) && t.category_id == Some(CATEGORY_SHIP)
        && [ATTR_SHIELD_CAPACITY, ATTR_ARMOR_HP, ATTR_STRUCTURE_HP, ATTR_SHIELD_RECHARGE_RATE, ATTR_CAPACITOR_CAPACITY, ATTR_RECHARGE_RATE]
            .iter().all(|&a| t.attribute(a).is_some_and(|v| v > 10.0))
        && module.attribute(ATTR_CPU).zip(t.fit_attribute(ATTR_CPU_OUTPUT)).is_some_and(|(need, out)| out >= need)
        && module.attribute(ATTR_POWER).zip(t.fit_attribute(ATTR_POWER_OUTPUT)).is_some_and(|(need, out)| out >= need))
        .max_by(|a, b| a.attribute(ATTR_CAPACITOR_CAPACITY).unwrap().total_cmp(&b.attribute(ATTR_CAPACITOR_CAPACITY).unwrap()))
        .expect("legal mutadaptive hull");
    (hull.type_id, module.type_id)
}

#[cfg(feature = "tests-combat")]
async fn run_remote_repair(effect_id: i32, layer: usize, interrupt: bool) {
    crate::tests::init_config();
    let db = Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = Arc::new(crate::sde::load(&db).await.unwrap());
    let effect = registry::resolve(&sde, effect_id).expect("remote repair effect");
    let effect_name = sde.dogma.effect(effect_id).unwrap().name.clone().unwrap();
    let module_type = sde.types.iter().find(|t| t.published == Some(true) && t.category_id == Some(CATEGORY_MODULE)
        && t.effects().iter().any(|e| e.effect_id == effect_id)
        && (effect_id == EFFECT_MUTADAPTIVE_REMOTE_ARMOR_REPAIRER || (effect.attribute(EffectAttribute::Duration).and_then(|a| t.attribute(a)).is_some_and(|v| v >= 3000.0 && v <= 30000.0)
        && effect.attribute(EffectAttribute::Discharge).and_then(|a| t.attribute(a)).is_some_and(|v| v > 0.0)
        && t.attribute([infinity_core::consts::dogma::ATTR_SHIELD_BONUS, infinity_core::consts::dogma::ATTR_ARMOR_DAMAGE_AMOUNT, infinity_core::consts::dogma::ATTR_STRUCTURE_DAMAGE_AMOUNT][layer]).is_some_and(|v| v > 0.0)))).expect("remote repair module").type_id;
    let ship_type = sde.types.iter().filter(|t| t.published == Some(true) && t.category_id == Some(CATEGORY_SHIP)
        && [ATTR_SHIELD_CAPACITY, ATTR_ARMOR_HP, ATTR_STRUCTURE_HP, ATTR_SHIELD_RECHARGE_RATE, ATTR_CAPACITOR_CAPACITY, ATTR_RECHARGE_RATE].iter().all(|&a| t.attribute(a).is_some_and(|v| v > 10.0)))
        .max_by(|a, b| a.attribute(ATTR_CAPACITOR_CAPACITY).unwrap().total_cmp(&b.attribute(ATTR_CAPACITOR_CAPACITY).unwrap())).expect("ship with health and capacitor").type_id;
    let (ship_type, module_type) = if effect_id == EFFECT_MUTADAPTIVE_REMOTE_ARMOR_REPAIRER {
        mutadaptive_types(&sde)
    } else { (ship_type, module_type) };
    let system = 1;
    let f = create(&db, ship_type, module_type, system).await.unwrap();
    let world = World::new(db.clone(), sde.clone(), 1);
    let test_world = world.clone();
    let test_db = db.clone();
    let result = tokio::spawn(async move {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let _peer = tokio::net::TcpStream::connect(listener.local_addr().unwrap()).await.unwrap();
        let (stream, addr) = listener.accept().await.unwrap();
        let login = Login { user_id: f.account, user_name: f.account.to_string(), role: 0, client_id: f.source, session_id: f.source, language_id: "EN".into() };
        let mut client = Client::new(Conn::new(stream, addr), Arc::new(Config::default()), test_db.clone(), sde, crate::chat::Hub::new("localhost", test_db.clone(), test_world.clone()), test_world.clone(), login);
        client.session.apply(vec![("charid", Value::Int(f.source)), ("shipid", Value::Int(f.ship)), ("solarsystemid", Value::Int(system))]);
        let required = [module_type, ship_type].into_iter()
            .flat_map(|ty| infinity_social::skills::requirements::requirements(&client.sde, ty))
            .fold(std::collections::BTreeMap::new(), |mut skills, (skill, level)| {
                skills.entry(skill).and_modify(|old: &mut i32| *old = (*old).max(level)).or_insert(level); skills
            });
        crate::services::skills::gm::apply(&mut client, f.source,
            infinity_social::skills::gm::Change::Set(required.into_iter().collect())).await.unwrap();
        crate::services::crimewatch::control::set_safety(&test_db, &test_world, f.source,
            crate::services::crimewatch::control::SafetyLevel::Full).await.unwrap();
        let (source_tx, mut source_rx) = tokio::sync::mpsc::unbounded_channel();
        client.notify_tx = source_tx;
        let (target_tx, mut target_rx) = tokio::sync::mpsc::unbounded_channel();
        test_world.register_pilot(f.target, target_tx);
        crate::services::effects::tests::fixture::admit(&test_db, &test_world, system, ball(f.ship, ship_type, f.source)).await;
        crate::services::effects::tests::fixture::admit(&test_db, &test_world, system, ball(f.victim, ship_type, f.target)).await;
        let checkpoint_gate = test_world.lock_condition_snapshot(system).await.unwrap();
        let (destiny_tx, mut destiny_rx) = tokio::sync::mpsc::unbounded_channel();
        test_world.observe(system, f.source, f.ship, destiny_tx).await.unwrap();
        let source_fit = Fit::load_in_space(&test_db, &test_world, system, f.source, f.ship).await.ok().unwrap();
        let resistance = effect.attribute(crate::services::effects::registry::EffectAttribute::Resistance)
            .expect("remote repair resistance selector");
        infinity_storage::dao::items::dogma::set_override(&test_db, f.victim, resistance, 0.5).await.unwrap();
        let target_fit = Fit::load_in_space(&test_db, &test_world, system, f.target, f.victim).await.ok().unwrap();
        assert_eq!(target_fit.dogma.value(Key::Ship, resistance), 0.5);
        let target_max = ShipStats::from_fit(&target_fit.dogma, Key::Ship).max;
        install_half(&test_world, system, f.ship, source_fit).await;
        install_half(&test_world, system, f.victim, target_fit).await;
        let source_before = condition(&test_world, system, f.ship).await.now;
        let target_before = condition(&test_world, system, f.victim).await.now;
        let target_db_before = infinity_storage::dao::items::dogma::overrides(&test_db, f.victim).await.unwrap();
        assert_eq!(target_db_before.iter().find(|row| row.attribute_id == resistance).map(|row| row.value), Some(0.5));
        let args = [Value::Int(f.module), Value::str(effect_name), Value::Int(f.victim), Value::Int(1)];
        let kwargs = Value::Dict(vec![]);
        let call = Call { request: None, service: "dogmaIM", method: "Activate", args: &args, kwargs: &kwargs, bound: false, bind_params: None };
        assert!(crate::services::dogma::dispatch(&mut client, &call).await.is_err(), "unlocked target must be refused");
        state().targets.entry(f.source).or_default().insert(f.victim);
        assert!(crate::services::dogma::dispatch(&mut client, &call).await.is_ok());
        if layer != 0 { assert_eq!(condition(&test_world, system, f.victim).await.now[layer], target_before[layer]); }
        let (event, payload) = source_rx.try_recv().unwrap();
        assert_eq!(event, "OnGodmaShipEffect");
        assert_eq!(&payload[..2], &[Value::Int(f.module), Value::Int(i64::from(effect_id))]);
        assert_eq!(payload[3], Value::Int(1));
        let fit = Fit::load_in_space(&test_db, &test_world, system, f.source, f.ship).await.ok().unwrap();
        let amount = fit.dogma.value(Key::Module(f.module), [infinity_core::consts::dogma::ATTR_SHIELD_BONUS, infinity_core::consts::dogma::ATTR_ARMOR_DAMAGE_AMOUNT, infinity_core::consts::dogma::ATTR_STRUCTURE_DAMAGE_AMOUNT][layer]);
        let expected = (target_before[layer] + amount * 0.5).min(target_max[layer]);
        let duration = fit.dogma.value(Key::Module(f.module), effect.attribute(EffectAttribute::Duration).unwrap()).max(250.0) as u64;
        assert!(test_world.after(system, 1500).await);
        if layer == 0 {
            assert!(condition(&test_world, system, f.victim).await.now[layer] > target_before[layer], "shield repairs at cycle start");
        } else {
            assert_eq!(condition(&test_world, system, f.victim).await.now[layer], target_before[layer], "armor and hull repair at cycle end");
        }
        if interrupt {
            state().targets.remove(&f.source);
            assert!(test_world.after(system, duration + 1500).await);
            assert_eq!(condition(&test_world, system, f.victim).await.now[layer], target_before[layer], "interrupted armor cycle must not repair");
            let mut stops = Vec::new();
            while let Ok((event, payload)) = source_rx.try_recv() {
                if event == "OnGodmaShipEffect" && payload.first() == Some(&Value::Int(f.module))
                    && payload.get(1) == Some(&Value::Int(i64::from(effect_id))) && payload.get(3) == Some(&Value::Int(0)) {
                    stops.push(payload);
                }
            }
            assert_eq!(stops.len(), 1, "canonical effect stop");
            let mut phases = Vec::new();
            while let Ok(delivery) = destiny_rx.try_recv() {
                match delivery {
                    crate::space::SceneDelivery::Destiny(events) => for event in &events.events() {
                        let Value::Tuple(parts) = event else { continue };
                        let Some(Value::Tuple(call)) = parts.get(1) else { continue };
                        if call.first() != Some(&Value::str("OnSpecialFX")) { continue; }
                        let Some(Value::Tuple(args)) = call.get(1) else { continue };
                        if args.first() == Some(&Value::Int(f.ship)) && args.get(1) == Some(&Value::Int(f.module))
                            && args.get(3) == Some(&Value::Int(f.victim)) {
                            phases.push(args[7].clone());
                        }
                    },
                    crate::space::SceneDelivery::Notify { event, .. } => assert_eq!(event, "OnFleetStateChange"),
                }
            }
            assert_eq!(phases, vec![Value::Int(1), Value::Int(0)], "canonical FX start and stop");
            return;
        }
        assert!(test_world.after(system, duration + 1500).await);
        let target_after = condition(&test_world, system, f.victim).await;
        assert!(target_after.now[layer] > target_before[layer]);
        assert!((target_after.now[layer] - expected).abs() < 1e-7 * expected.max(1.0));
        assert!(infinity_storage::dao::items::dogma::overrides(&test_db, f.victim).await.unwrap()
            .iter().all(|row| ![ATTR_SHIELD_CHARGE, ATTR_ARMOR_DAMAGE, ATTR_HULL_DAMAGE].contains(&row.attribute_id)));
        let capacity = fit.dogma.value(Key::Ship, ATTR_CAPACITOR_CAPACITY);
        let need = fit.dogma.value(Key::Module(f.module), effect.attribute(EffectAttribute::Discharge).unwrap());
        let remaining = state().capacitor[&f.ship].0;
        assert!((remaining - (capacity - need)).abs() < 1e-7 * capacity, "normal remote repair consumes capacitor");
        assert_eq!(condition(&test_world, system, f.ship).await.now, source_before);
        let (event, payload) = target_rx.try_recv().unwrap();
        assert_eq!(event, "OnModuleAttributeChanges");
        let [Value::List(changes)] = payload.as_slice() else { panic!("expected target HUD changes") };
        assert_eq!(changes.len(), 3);
        for (i, (change, attr)) in changes.iter().zip([ATTR_SHIELD_CHARGE, ATTR_ARMOR_DAMAGE, ATTR_HULL_DAMAGE]).enumerate() {
            let Value::Tuple(row) = change else { panic!("expected target attribute row") };
            assert_eq!(&row[..4], &[Value::str("OnModuleAttributeChange"), Value::Int(f.target), Value::Int(f.victim), Value::Int(i64::from(attr))]);
            if i > 0 {
                assert_eq!(row[5], Value::Float(target_after.stats.max[i] - target_after.now[i]));
                assert_eq!(row[6], Value::Float(target_after.stats.max[i] - target_before[i]));
            }
        }
        let repaired = target_after.now[layer];
        drop(checkpoint_gate);
        test_world.flush_positions().await.unwrap();
        let rows = infinity_storage::dao::items::dogma::overrides(&test_db, f.victim).await.unwrap();
        let persisted = rows.iter().find(|row| row.attribute_id == [ATTR_SHIELD_CHARGE, ATTR_ARMOR_DAMAGE, ATTR_HULL_DAMAGE][layer]).unwrap().value;
        if layer == 0 {
            assert!((repaired..=target_max[layer]).contains(&persisted));
        } else {
            assert_eq!(persisted, target_max[layer] - repaired);
        }
        if layer == 1 {
            // A real Remote source at full HP: reserve/commit/release succeeds
            // with zero accepted delta, so no HP revision or target notice is
            // produced, while the helper inherits the recipient's remaining
            // weapons deadline through the accepted hook.
            let fit = Fit::load_in_space(&test_db, &test_world, system, f.target, f.victim).await.unwrap();
            let stats = ShipStats::from_fit(&fit.dogma, Key::Ship);
            test_world.with(system, move |s| s.install_condition(f.victim, Condition {
                now: stats.max, stats,
                shield_at: filetime_now(),
            }, fit)).await.unwrap();
            crate::services::crimewatch::control::set_safety(&test_db, &test_world, f.source, crate::services::crimewatch::control::SafetyLevel::Full).await.unwrap();
            let deadline = crate::services::crimewatch::control::set_timer(&test_db, &test_world, f.target,
                crate::services::crimewatch::control::TimerChange {
                    kind: crate::services::crimewatch::control::TimerKind::Weapons, duration_ms: 60_000,
                }).await.unwrap().weapons;
            while target_rx.try_recv().is_ok() {}
            let generation = crate::space::targeting::next_generation();
            let facts = test_world.with(system, move |s| s.prepare_combat_source(f.ship, None, Some(i64::from(effect_id)), None,
                infinity_service::facts::FactOrigin::Natural, generation, 9, 1, |_| true)).await.unwrap().unwrap();
            let full = condition(&test_world, system, f.victim).await;
            damage::repair_target(&test_world, system, f.victim, layer, 5.0, None,
                crate::space::combat::RepairSource::Remote(facts), move |s| s.contains(f.victim)).await.unwrap();
            assert_eq!(condition(&test_world, system, f.victim).await.now, full.now, "zero delta keeps HP");
            assert!(target_rx.try_recv().is_err(), "zero delta emits no target notice");
            assert!(deadline.is_some());
            assert_eq!(crate::services::crimewatch::control::snapshot(&test_db, f.source).await.unwrap().weapons, deadline,
                "accepted assistance inherits the recipient's original deadline");
            crate::services::crimewatch::control::clear(&test_db, &test_world, f.source).await.unwrap();
            damage::repair_target(&test_world, system, f.victim, layer, 5.0, None,
                crate::space::combat::RepairSource::Remote(facts), move |s| s.contains(f.victim)).await.unwrap();
            assert_eq!(crate::services::crimewatch::control::snapshot(&test_db, f.source).await.unwrap().weapons, None,
                "replayed repair cannot inherit again");
            assert_eq!(condition(&test_world, system, f.victim).await.now, full.now);
            while let Ok((event, _)) = target_rx.try_recv() { assert_ne!(event, "OnModuleAttributeChanges"); }
            let fit = Fit::load_in_space(&test_db, &test_world, system, f.target, f.victim).await.unwrap();
            let restored = target_after.clone();
            test_world.with(system, move |s| s.install_condition(f.victim, restored, fit)).await.unwrap();
        }
        state().targets.remove(&f.source);
        damage::repair_target(&test_world, system, f.victim, layer, 1.0, None, crate::space::combat::RepairSource::Local,
            move |_| state().targets.get(&f.source).is_some_and(|targets| targets.contains(&f.victim))).await.ok().unwrap();
        assert_eq!(condition(&test_world, system, f.victim).await.now[layer], repaired, "lost lock");
        let old_generation = Arc::new(AtomicBool::new(false));
        state().active.insert(f.module, ActiveModule { char_id: f.source, stop: Arc::new(AtomicBool::new(false)), forced_inactive: false });
        damage::repair_target(&test_world, system, f.victim, layer, 1.0, None, crate::space::combat::RepairSource::Local,
            move |_| state().active.get(&f.module).is_some_and(|active| Arc::ptr_eq(&active.stop, &old_generation))).await.ok().unwrap();
        assert_eq!(condition(&test_world, system, f.victim).await.now[layer], repaired, "stale generation");
        state().active.remove(&f.module);
        test_world.remove_ball(system, f.victim).await;
        let mut distant = ball(f.victim, ship_type, f.target);
        distant.pos = [1_000_000_000.0, 0.0, 0.0];
        distant.old_pos = distant.pos;
        test_world.add_ship(system, distant).await.unwrap();
        let target_fit = Fit::load_in_space(&test_db, &test_world, system, f.target, f.victim).await.ok().unwrap();
        test_world.with(system, move |s| s.install_condition(f.victim, target_after, target_fit)).await.unwrap();
        damage::repair_target(&test_world, system, f.victim, layer, 1.0, None, crate::space::combat::RepairSource::Local, move |s| {
            s.sampled_ball(f.ship).zip(s.sampled_ball(f.victim)).is_some_and(|(a, b)| crate::space::dist(a.pos, b.pos) < 1000.0)
        }).await.ok().unwrap();
        assert_eq!(condition(&test_world, system, f.victim).await.now[layer], repaired, "out of range");
        test_world.remove_ball(system, f.victim).await;
        damage::repair_target(&test_world, system, f.victim, layer, 1.0, None, crate::space::combat::RepairSource::Local, move |s| s.contains(f.victim)).await.ok().unwrap();
        assert_eq!(infinity_storage::dao::items::dogma::overrides(&test_db, f.victim).await.unwrap().iter().find(|row| row.attribute_id == [ATTR_SHIELD_CHARGE, ATTR_ARMOR_DAMAGE, ATTR_HULL_DAMAGE][layer]).unwrap().value,
            persisted, "target removed");
    }).await;
    world.unobserve(f.source);
    world.remove_ball(system, f.ship).await;
    world.remove_ball(system, f.victim).await;
    world.unregister_pilot_generation(f.target, None);
    let flush = world.flush_positions().await;
    forget_ship(f.ship);
    forget_ship(f.victim);
    state().targets.remove(&f.source);
    drop(world);
    let rows = crate::services::tests::fixture::capture_fixture_rows(&db, &[
        crate::services::tests::fixture::Fixture { account: f.account, character: f.source },
        crate::services::tests::fixture::Fixture { account: f.account, character: f.target },
    ], &[f.ship, f.victim, f.module]).await.unwrap();
    cleanup(&db, f).await.unwrap();
    crate::services::tests::fixture::assert_fixture_removed(&db, &rows).await.unwrap();
    flush.unwrap();
    result.unwrap();
}

#[cfg(feature = "tests-combat")] #[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run serially"]
async fn remote_shield_activation_db_smoke() { run_remote_repair(EFFECT_REMOTE_SHIELD_BOOSTER, 0, false).await; }

#[cfg(feature = "tests-combat")] #[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run serially"]
async fn remote_armor_activation_db_smoke() { run_remote_repair(EFFECT_REMOTE_ARMOR_REPAIRER, 1, false).await; }

#[cfg(feature = "tests-combat")] #[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run serially"]
async fn remote_hull_activation_db_smoke() { run_remote_repair(EFFECT_REMOTE_HULL_REPAIRER, 2, false).await; }

#[cfg(feature = "tests-combat")] #[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run serially"]
async fn mutadaptive_remote_activation_db_smoke() { run_remote_repair(EFFECT_MUTADAPTIVE_REMOTE_ARMOR_REPAIRER, 1, false).await; }

#[cfg(feature = "tests-combat")] #[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run serially"]
async fn remote_armor_lock_loss_interruption_db_smoke() { run_remote_repair(EFFECT_REMOTE_ARMOR_REPAIRER, 1, true).await; }
