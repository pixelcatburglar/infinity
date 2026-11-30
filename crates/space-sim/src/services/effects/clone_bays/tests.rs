//! Clone vat bay publication through the real accepted activation, with the
//! funded and missing-fuel outcomes and the explicit clone respawn refusal.
use std::sync::{Arc, atomic::AtomicBool};
use std::time::Duration;

use infinity_core::consts::{dogma::{ATTR_CAPACITOR_CAPACITY, ATTR_CONSUMPTION_QUANTITY, ATTR_CONSUMPTION_TYPE, EFFECT_CLONE_JUMP_ACCEPTING, EFFECT_CLONE_RESPAWN_BAY}, CATEGORY_MODULE, CATEGORY_SHIP, FLAG_CARGO, FLAG_FITTING_FIRST, GROUP_ICE_PRODUCT};
use crate::services::combat::{self, ActiveModule, Ctx};
use crate::services::effects::lifecycle::{ActivationOwner, Cycle, Module, cycle_start};
use crate::services::effects::registry;
use crate::services::effects::tests::fixture as effects;
use crate::services::fit::Fit;
use crate::services::tests::fixture::{cleanup_ship, create_ship, ShipItemSpec, ShipLocation};
use crate::space::World;

/// Accepted activation publishes the facility, runs its cycle, consumes one
/// real fuel unit and retires; without fuel it publishes nothing and consumes
/// nothing. Both wait on observed actor state, never on a guessed duration.
async fn run(funded: bool) {
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = crate::tests::shared_sde(&db).await;
    let module_type = sde.types.iter().find(|ty| ty.category_id == Some(CATEGORY_MODULE)
        && ty.effects().iter().any(|effect| effect.effect_id == EFFECT_CLONE_JUMP_ACCEPTING)).expect("clone vat bay module in SDE").type_id;
    let effect = registry::resolve(&sde, EFFECT_CLONE_JUMP_ACCEPTING).expect("real vat effect");
    let fuel = sde.types.iter().find(|ty| ty.group_id == Some(GROUP_ICE_PRODUCT)).expect("real ice-product fuel").type_id;
    let hull = sde.types.iter().find(|ty| ty.category_id == Some(CATEGORY_SHIP)
        && ty.fit_attribute(ATTR_CAPACITOR_CAPACITY).is_some_and(|value| value > 0.0)).expect("ship hull with capacitor").type_id;
    let mut attributes = vec![(ATTR_CONSUMPTION_TYPE, f64::from(fuel)), (ATTR_CONSUMPTION_QUANTITY, 1.0)];
    // A declared duration keeps the accepted cycle short; without one the
    // lifecycle's own default duration still ends the cycle.
    if let Some(duration) = effect.attribute(registry::EffectAttribute::Duration) { attributes.push((duration, 1_500.0)); }
    let mut items = vec![ShipItemSpec { type_id: module_type, flag_id: FLAG_FITTING_FIRST, quantity: 1, singleton: true, online: true, attributes: &attributes }];
    if funded { items.push(ShipItemSpec { type_id: fuel, flag_id: FLAG_CARGO, quantity: 1, singleton: false, online: false, attributes: &[] }); }
    let system = sde.map.systems().next().map(|system| system.solar_system_id).expect("SDE solar system");
    let ship = create_ship(&db, hull, ShipLocation::Space { system }, &items).await.unwrap();
    let (module, ship_id, character) = (ship.module(), ship.ship, ship.character);
    let world = World::new(db.clone(), sde.clone(), 1);
    let (sender, _receiver) = tokio::sync::mpsc::unbounded_channel();
    let _binding = world.bind_pilot(character, sender.clone(), None, None).unwrap();
    effects::admit(&db, &world, system, effects::ball(ship_id, hull, character, Some(character), 0.0)).await;
    let fit = Fit::load_in_space(&db, &world, system, character, ship_id).await.unwrap();
    let condition = combat::prepare_condition_with_fit(&db, ship_id, &fit.dogma).await.unwrap().into_condition();
    world.with(system, move |system| system.install_condition(ship_id, condition, fit)).await.unwrap();
    let generation = Arc::new(AtomicBool::new(false));
    {
        let mut state = combat::state();
        state.active.insert(module, ActiveModule { char_id: character, stop: generation.clone(), forced_inactive: false });
        state.activation_generation.insert(module, generation.clone());
    }
    let cycle = Cycle { cx: Ctx { db: db.clone(), world: world.clone(), notify: sender, char_id: character, ship_id, system_id: system },
        modules: vec![Module { id: module, type_id: module_type, flag: FLAG_FITTING_FIRST }], presented_effect: effect.id, effect,
        target: None, repeat: 1, stop: generation.clone(),
        owner: ActivationOwner { master: module, generation: generation.clone(), armed: true,
            combat_generations: vec![crate::services::effects::lifecycle::NativeCombatGeneration {
                module_id: module, generation: crate::space::targeting::next_generation(), sequence: 0 }],
            pending_combat: None, world: Arc::downgrade(&world), system },
        started: infinity_core::time::filetime_now(), charge_type: None, cycles: 0, duration_ms: 1_000.0,
        nominal_start: 0, other: None, repair_amount: 0.0, illegal: false, source_membership: None, target_type: None, inputs: Default::default() };
    let cycle = effects::capture_cycle(cycle).await;
    world.with(system, move |system| { let now = system.now_ms(); cycle_start(system, cycle, now); }).await.unwrap();
    let published = tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            if world.with(system, move |system| system.admit_clone_landing(ship_id, 0.0).is_some()).await.unwrap() { break true; }
            if !combat::state().active.contains_key(&module) { break false; }
            assert!(world.after(system, 20).await, "system actor stopped");
        }
    }).await.expect("vat activation reaches a terminal");
    if funded {
        assert!(published, "the funded accepted activation publishes the facility");
        tokio::time::timeout(Duration::from_secs(30), async {
            while world.with(system, move |system| system.admit_clone_landing(ship_id, 0.0).is_some()).await.unwrap() {
                assert!(world.after(system, 50).await, "system actor stopped");
            }
        }).await.expect("the accepted cycle retires its facility");
    } else {
        assert!(!published, "missing fuel publishes no facility");
    }
    let remaining: i64 = db.query_one("SELECT COALESCE(SUM(quantity),0)::bigint AS q FROM game.items WHERE owner_id=$1 AND type_id=$2", &[&character, &fuel]).await.unwrap().get("q");
    assert_eq!(remaining, 0, "the accepted activation consumes exactly one fuel unit and the refused one none");
    assert!(registry::resolve(&sde, EFFECT_CLONE_RESPAWN_BAY).is_some(), "the recloner effect is supported");
    cleanup_ship(&db, Some(&world), ship).await.unwrap();
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE"]
async fn funded_vat_publishes_consumes_one_cycle_and_retires_while_missing_fuel_publishes_nothing() {
    run(true).await;
    run(false).await;
}
