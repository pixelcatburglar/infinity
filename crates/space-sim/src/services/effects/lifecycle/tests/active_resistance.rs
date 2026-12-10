//! Published active shield resistance changes actual four-type incoming damage.
use crate::services::effects::tests::{active_flow::*, fixture::{self, InSpace}};
use crate::services::combat::damage::{apply_damage_in_actor, DamageSource};
use infinity_core::consts::dogma::*;
use marshal::Value;

/// SDE published Multispectrum Shield Hardener I and its active resistance effect.
const HARDENER: i32 = 2281;
const EFFECT: i32 = 5230;
const RESONANCES: [i32; 4] = [ATTR_SHIELD_EM_DAMAGE_RESONANCE, ATTR_SHIELD_THERMAL_DAMAGE_RESONANCE,
    ATTR_SHIELD_KINETIC_DAMAGE_RESONANCE, ATTR_SHIELD_EXPLOSIVE_DAMAGE_RESONANCE];

async fn hits(space: &InSpace) -> [f64; 4] {
    let ship = space.fixture.ship;
    let db = space.client.db.clone();
    let system = space.system;
    let (expected, old, new, observed) = space.client.world.with(system, move |s| -> std::result::Result<_, String> {
        let expected = s.with_combat_fit(ship, |fit, key, _| RESONANCES.map(|a| fit.dogma.value(key, a)))
            .ok_or("missing fitted actor defense")?;
        let (_, old) = s.combat_health_scalars(ship).ok_or("missing initial actor health")?;
        let mut observed = [(0.0, false, false); 4];
        for (index, observation) in observed.iter_mut().enumerate() {
            let facts = s.prepare_combat_source(ship, None, None, None, infinity_service::facts::FactOrigin::Natural,
                crate::space::targeting::next_generation(), 1, 1, |_| true)
                .map_err(|error| format!("four-type combat source: {error:?}"))?;
            let mut raw = [0.0; 4]; raw[index] = 10.0;
            let (outcome, receipt) = apply_damage_in_actor(s, &db, system, ship, raw, DamageSource { facts: Some(facts), ..Default::default() }, false)
                .map_err(|error| format!("four-type hit: {error:?}"))?.ok_or("four-type hit was not accepted")?;
            *observation = (outcome.dealt, outcome.lethal, receipt.is_none());
        }
        let (_, new) = s.combat_health_scalars(ship).ok_or("missing final actor health")?;
        Ok((expected, old, new, observed))
    }).await.expect("loaded system actor").expect("four-type damage observations");
    let mut dealt = [0.0; 4];
    for (index, (amount, lethal, no_receipt)) in observed.into_iter().enumerate() {
        assert!(!lethal && no_receipt);
        assert!((amount - 10.0 * expected[index]).abs() < 1e-8, "stale actor resistance for damage type {index}");
        dealt[index] = amount;
    }
    assert!((old[0] - new[0] - dealt.iter().sum::<f64>()).abs() < 1e-6, "actual shield HP must consume fitted resistance");
    assert_eq!(&old[1..], &new[1..], "high shield damage cannot reach armor");
    dealt
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run serially"]
async fn published_hardener_rebases_real_damage_and_restores_on_stop_and_empty_capacitor() {
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = crate::tests::shared_sde(&db).await;
    assert_eq!(sde.types.get(HARDENER).unwrap().published, Some(true));
    let mut space = fixture::in_space(&db, &sde, HARDENER, EFFECT, &[(ATTR_CAPACITOR_NEED, 100.0)], &[], None, None).await;
    let result = crate::tests::catch_scenario(async {
        let (ship, module, owner) = (space.fixture.ship, space.module, space.fixture.character);
        fixture::gm_value(&mut space.client, ship, ATTR_SHIELD_CAPACITY, 1e6).await;
        fixture::gm_value(&mut space.client, ship, ATTR_SHIELD_RECHARGE_RATE, 1e30).await;
        fixture::gm_value(&mut space.client, ship, ATTR_RECHARGE_RATE, 1e30).await;
        assert!(space.client.world.with(space.system, move |s| s.set_condition_fraction_mask(ship, 1, 1.0)).await.unwrap());
        let (max, now) = space.client.world.with(space.system, move |s| s.combat_health_scalars(ship)).await.flatten().unwrap();
        assert_eq!((max[0], now[0]), (1e6, 1e6));
        space.client.login.role = 0;
        let baseline = hits(&space).await;
        let factors = space.client.world.with(space.system, move |s| s.with_combat_fit(ship, move |fit, _, _| {
            RESONANCES.map(|attribute| {
                let modifier = fit.dogma.sde().dogma.effect(EFFECT).unwrap().modifiers().iter()
                    .find(|m| m.domain == "shipID" && m.modified == attribute).expect("hardener resistance modifier");
                assert_eq!(modifier.op, infinity_core::consts::dogma::operations::OP_POST_PERCENT);
                1.0 + fit.dogma.value(infinity_dogma::Key::Module(module), modifier.modifying) / 100.0
            })
        })).await.flatten().unwrap();
        let _ = drain(&mut space);
        start(&mut space, EFFECT).await;
        let on = events_until(&mut space, |events| macs(events, owner).iter().filter(|r| r.0 == ship && RESONANCES.contains(&(r.1 as i32))).count() == 4).await;
        assert!(ordered(&on, module, i64::from(EFFECT), 1));
        let active = hits(&space).await;
        for i in 0..4 {
            assert!(active[i] < baseline[i]);
            assert!((active[i] - baseline[i] * factors[i]).abs() < 1e-8, "damage type {i} must obey the loaded effect operand");
        }
        let _ = drain(&mut space);
        stop(&mut space, EFFECT).await;
        let off = drain(&mut space);
        assert!(ordered(&off, module, i64::from(EFFECT), 0));
        assert_eq!(hits(&space).await, baseline, "manual stop must restore actor defense");
        start(&mut space, EFFECT).await;
        let _ = events_until(&mut space, |events| macs(events, owner).iter().any(|r| r.0 == ship && r.1 == i64::from(RESONANCES[0]) && r.3 < r.2)).await;
        assert_eq!(hits(&space).await, active);
        empty_capacitor(&space).await;
        let _ = drain(&mut space);
        retired(&space).await;
        let auto = drain(&mut space);
        assert!(auto.iter().any(|(name, args)| name == "OnEffectMessage" && args.first() == Some(&Value::str("NotEnoughCharge"))));
        assert!(ordered(&auto, module, i64::from(EFFECT), 0));
        assert_eq!(hits(&space).await, baseline, "unpaid repeat must clear the active defense");
    }).await;
    fixture::teardown(&db, space).await;
    if let Err(panic) = result { std::panic::resume_unwind(panic); }
}
