//! Real-SDE mining delivery, natural area damage/loss and fitted suppression.
//! Dedicated database tests are source-only until explicitly run by the lead.
use super::*;
use crate::services::{drones::tests::fixture::Fixture, fit::Fit};
use infinity_core::consts::{dogma::{*, mining::*}, *};
use infinity_storage::dao::asteroids::NewAsteroid;
use marshal::Value;
use serde_json::json;

/// SDE typeIDs: Mercoxit, Modulated Deep Core Miner II and Mercoxit Mining Crystal I.
const MERCOXIT: i32 = 11396;
const DEEP_CORE_MINER: i32 = 18068;
const MERCOXIT_CRYSTAL: i32 = 18054;
/// Large fixture health leaves the miner alive to consume damage notifications.
const MINER_HEALTH: f64 = 1_000_000.0;

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with real SDE; run serially"]
async fn committed_mercoxit_pulse_damages_and_settles_loss() {
    let mut f = Fixture::real_system().await;
    if !crate::lua::enabled() {
        let config = infinity_config::Config::load(std::mem::size_of::<crate::dao::mining_ledger::progress::ProgressLog>())
            .expect("mining cloud content configuration");
        crate::services::tests::fixture::start_content_host(&config, &f.db, &f.sde, &f.world).await;
    }
    let (system, ship, owner) = (f.system, f.ship, f.owner);
    let center = f.world.with(system, move |s| s.sample_position(ship)).await.flatten().unwrap();
    let ore = f.sde.types.get(MERCOXIT).unwrap();
    let volume = ore.volume.unwrap();
    let module: i64 = f.db.query_one("INSERT INTO game.items(type_id,owner_id,location_id,flag_id,quantity,singleton,online) VALUES($1,$2,$3,$4,1,true,true) RETURNING item_id",
        &[&DEEP_CORE_MINER, &owner, &ship, &FLAG_HI_SLOT_FIRST]).await.unwrap().get("item_id");
    for (item, attr, value) in [(module, crate::services::mining::ATTR_MINING_AMOUNT, volume),
        (ship, ATTR_CAPACITY, volume * 10.0), (ship, ATTR_GENERAL_MINING_HOLD_CAPACITY, 0.0),
        (ship, ATTR_SHIELD_CHARGE, MINER_HEALTH),
        (ship, ATTR_SHIELD_CAPACITY, MINER_HEALTH), (ship, ATTR_ARMOR_HP, MINER_HEALTH), (ship, ATTR_STRUCTURE_HP, MINER_HEALTH)] {
        f.set(item, attr, value).await;
    }
    let rock = infinity_storage::dao::asteroids::insert_batch(&f.db, system,
        &[NewAsteroid { field: system, type_id: MERCOXIT, quantity: 1, radius: 1.0, pos: center }]).await.unwrap()[0].id;
    crate::services::mining::tests::publish_fixture(&f.db, &f.world, system, system).await;
    let result = crate::tests::catch_scenario(async {
        let (guest, victim) = f.add_pilot().await;
        for attr in [ATTR_SHIELD_CAPACITY, ATTR_SHIELD_CHARGE, ATTR_ARMOR_HP, ATTR_STRUCTURE_HP] { f.set(victim, attr, 1.0).await; }
        for (character, hull) in [(owner, ship), (guest, victim)] {
            let fit = Fit::load(&f.db, f.sde.clone(), character, hull).await.unwrap();
            let condition = crate::services::combat::prepare_condition_with_fit(&f.db, hull, &fit.dogma).await.unwrap();
            f.world.with(system, move |s| s.install_condition(hull, condition.into_condition(), fit)).await.unwrap();
        }
        let pulse = Cloud::prepare(&f.world, system, ship, owner, rock, MERCOXIT).await.unwrap().unwrap();
        assert_eq!((pulse.source.entity.item_id, pulse.source.entity.type_id, pulse.source.actual_actor_character), (rock, MERCOXIT, None));
        let natural_source = !pulse.source.source_is_npc && pulse.source.context.origin == infinity_service::facts::FactOrigin::Natural;
        drop(pulse);
        let before = crate::dao::mining_ledger::list(&f.db, owner, i64::MIN, i64::MAX).await.unwrap().len();
        // A full hold must neither deliver ore nor release a cloud, even for
        // a draw that would certainly trigger on the completed cycle below.
        f.set(ship, ATTR_CAPACITY, 0.0).await;
        let fit = Fit::load(&f.db, f.sde.clone(), owner, ship).await.unwrap();
        let refused_inputs = crate::services::effects::parameters::MiningInputs {
            range: fit.dogma.value(Key::Module(module), ATTR_MAX_RANGE),
            values: crate::services::mining::yield_values(&fit.dogma, Key::Module(module)),
            destination: crate::services::mining::destination(&fit, MERCOXIT).map(|capacity| Some((capacity.flag(), capacity))),
        };
        let (notify, _refused_notices) = tokio::sync::mpsc::unbounded_channel();
        let refused = crate::services::mining::extract_with_cloud_draw(&f.db, &f.world, &notify, owner, ship, system,
            refused_inputs, module, DEEP_CORE_MINER, FLAG_HI_SLOT_FIRST, rock, || 0.0).await;
        let Err(infinity_service::call::CallError::User { msg, dict }) = refused else {
            panic!("zero-capacity cargo must reject extraction");
        };
        assert_eq!(msg, infinity_core::messages::MSG_NOT_ENOUGH_CARGO_SPACE);
        assert!(dict.iter().any(|(name, value)| name == "available" && value == &Value::Float(0.0)));
        assert!(dict.iter().any(|(name, value)| name == "volume" && value == &Value::Float(volume)));
        assert_eq!(infinity_storage::dao::asteroids::lock(&f.db, system, rock, MERCOXIT).await.unwrap(), Some(1));
        assert_eq!(crate::dao::mining_ledger::list(&f.db, owner, i64::MIN, i64::MAX).await.unwrap().len(), before);
        assert!(f.world.with(system, move |s| s.ball(victim).is_some()).await.unwrap());
        f.set(ship, ATTR_CAPACITY, volume * 10.0).await;
        let now = infinity_core::time::filetime_now();
        let entries: Vec<_> = [ATTR_SHIELD_CHARGE, ATTR_ARMOR_DAMAGE, ATTR_HULL_DAMAGE].into_iter().enumerate().map(|(i, attr)| {
            let old = if i == 0 { MINER_HEALTH } else { 0.0 };
            json!({"type":"tuple","items":[{"type":"text","value":"OnModuleAttributeChange"},
                {"type":"int","value":owner},{"type":"int","value":ship},{"type":"int","value":attr},
                {"type":"int","min":now,"max":now + FILETIME_MINUTE},
                {"type":"float","min":0.0,"max":old},{"type":"float","value":old},{"type":"none"}]})
        }).collect();
        let expected = vec![json!({"id":"health","kind":"notification","stream":owner.to_string(),
            "service":"OnModuleAttributeChanges","method":"OnModuleAttributeChanges","args":[],"kwargs":{},
            "expected":{"type":"tuple","items":[{"type":"list","items":entries}]}}),
            json!({"id":"settled","kind":"state","observed":{"ore":1,"ledger_delta":1,"rock_removed":true,"victim_lost":true,"natural_source":true}})];
        let mut capture = crate::services::tests::journal::Capture::freeze(crate::services::tests::journal::HIC_DEPLOYABLES,
            "mercoxit-cloud", "services::mining::cloud::tests::committed_mercoxit_pulse_damages_and_settles_loss", expected);
        let (sender, mut notices) = tokio::sync::mpsc::unbounded_channel();
        f.world.register_pilot(owner, sender);
        let fit = Fit::load(&f.db, f.sde.clone(), owner, ship).await.unwrap();
        let inputs = crate::services::effects::parameters::MiningInputs {
            range: fit.dogma.value(Key::Module(module), ATTR_MAX_RANGE),
            values: crate::services::mining::yield_values(&fit.dogma, Key::Module(module)),
            destination: crate::services::mining::destination(&fit, MERCOXIT).map(|capacity| Some((capacity.flag(), capacity))),
        };
        let (notify, _delivery_notices) = tokio::sync::mpsc::unbounded_channel();
        let delivered = crate::services::mining::extract_with_cloud_draw(&f.db, &f.world, &notify, owner, ship, system,
            inputs, module, DEEP_CORE_MINER, FLAG_HI_SLOT_FIRST, rock, || 0.0).await.unwrap();
        assert_eq!(delivered.outcome, Some(crate::lua::events::ModuleCycleOutcome::Completed));
        assert!(!delivered.repeat && delivered.error.is_none(),
            "extraction repeat={} outcome={:?} error={:?}", delivered.repeat, delivered.outcome, delivered.error);
        assert_eq!(infinity_storage::dao::asteroids::lock(&f.db, system, rock, MERCOXIT).await.unwrap(), None);
        let quantity: i64 = f.db.query_one("SELECT COALESCE(sum(quantity),0)::bigint AS quantity FROM game.items WHERE owner_id=$1 AND location_id=$2 AND type_id=$3", &[&owner, &ship, &MERCOXIT]).await.unwrap().get("quantity");
        assert_eq!(quantity, 1);
        let ledger = crate::dao::mining_ledger::list(&f.db, owner, i64::MIN, i64::MAX).await.unwrap();
        assert_eq!(ledger.len(), before + 1);
        assert_eq!((ledger[0].type_id, ledger[0].quantity, ledger[0].quantity_wasted), (MERCOXIT, 1, 0));
        let rock_removed = f.world.with(system, move |s| s.ball(rock).is_none()).await.unwrap();
        let victim_lost = f.world.with(system, move |s| s.ball(victim).is_none()).await.unwrap();
        assert!(rock_removed && victim_lost);
        let health = f.world.with(system, move |s| s.combat_health_scalars(ship).unwrap().1).await.unwrap();
        assert!(health[0] < MINER_HEALTH && health[1] == 0.0 && health[2] == 0.0);
        let mut recorded = false;
        while let Ok((event, args)) = notices.try_recv() {
            if event == "OnModuleAttributeChanges" && !recorded {
                assert!(matches!(&args[..], [Value::List(changes)] if changes.len() == 3));
                capture.notification("health", owner, &event, &args);
                recorded = true;
            }
        }
        assert!(recorded);
        capture.state("settled", json!({"ore":quantity,"ledger_delta":ledger.len()-before,"rock_removed":rock_removed,"victim_lost":victim_lost,"natural_source":natural_source}));
        capture.finish();
    }).await;
    f.db.execute("DELETE FROM game.asteroids WHERE asteroid_id=$1", &[&rock]).await.unwrap();
    f.db.execute("DELETE FROM game.asteroid_fields WHERE field_id=$1 AND system_id=$1", &[&system]).await.unwrap();
    f.cleanup().await;
    if let Err(error) = result { std::panic::resume_unwind(error); }
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with real SDE; run serially"]
async fn deep_core_skill_suppresses_chance_without_inventing_crystal_bonus() {
    let f = Fixture::new().await;
    let result = crate::tests::catch_scenario(async {
        let module: i64 = f.db.query_one("INSERT INTO game.items(type_id,owner_id,location_id,flag_id,quantity,singleton,online) VALUES($1,$2,$3,$4,1,true,true) RETURNING item_id",
            &[&DEEP_CORE_MINER, &f.owner, &f.ship, &FLAG_HI_SLOT_FIRST]).await.unwrap().get("item_id");
        let skill = f.sde.types.iter().find(|t| t.effects().iter().any(|e| e.effect_id == EFFECT_DAMAGE_CLOUD_CHANCE_REDUCTION_FIXED)).unwrap().type_id;
        let base = f.sde.types.get(MERCOXIT).unwrap().attribute(ATTR_DAMAGE_CLOUD_CHANCE).unwrap();
        let mut probabilities = Vec::new();
        for level in [0, 5] {
            let fences = crate::services::effects::online::capture_online_fences(&f.world, &[f.owner]).await;
            let now = infinity_core::time::filetime_now();
            let sde = f.sde.clone();
            let owner = f.owner;
            let world = &f.world;
            f.db.transaction(|tx, outbox: &mut crate::db::outbox::Outbox<crate::services::effects::online::OnlineChanged>| {
                let fences = fences.clone();
                let sde = sde.clone();
                Box::pin(async move { infinity_social::skills::gm::apply_tx(tx, outbox, &sde, &fences, owner,
                    infinity_social::skills::gm::Change::Set(vec![(skill, level)]), now).await })
            }, |value, outbox| async move { crate::services::effects::online::dispatch_changed_world(value, outbox, world) }).await.unwrap();
            let fit = Fit::load(&f.db, f.sde.clone(), f.owner, f.ship).await.unwrap();
            probabilities.push(fit.dogma.value_with_base(Key::Char, ATTR_DAMAGE_CLOUD_CHANCE, base));
        }
        assert_eq!(probabilities[0], base);
        assert_eq!(probabilities, vec![0.05, 0.025], "SDE Mercoxit at Deep Core Mining levels zero and five");
        assert!(probabilities[1] > 0.0 && probabilities[1] < probabilities[0]);
        let skill_data = f.sde.types.get(skill).unwrap();
        let reduction = skill_data.attribute(ATTR_DAMAGE_CLOUD_CHANCE_REDUCTION).unwrap() * 5.0;
        assert!((probabilities[1] - base * (1.0 + reduction / infinity_dogma::PERCENT_SCALE)).abs() < f64::EPSILON);
        let crystal = f.sde.types.get(MERCOXIT_CRYSTAL).unwrap();
        assert!(crystal.modifiers(&f.sde.dogma, ATTR_DAMAGE_CLOUD_CHANCE).next().is_none());
        assert!(infinity_storage::dao::items::combat::apply_loads(&f.db, f.ship,
            &[(module, FLAG_HI_SLOT_FIRST, MERCOXIT_CRYSTAL, 1, 1, None)]).await.unwrap());
        let fit = Fit::load(&f.db, f.sde.clone(), f.owner, f.ship).await.unwrap();
        assert_eq!(fit.dogma.source_type(Key::Charge(module)), Some(MERCOXIT_CRYSTAL));
        assert_eq!(fit.dogma.value_with_base(Key::Char, ATTR_DAMAGE_CLOUD_CHANCE, base), probabilities[1]);
    }).await;
    f.cleanup().await;
    if let Err(error) = result { std::panic::resume_unwind(error); }
}
