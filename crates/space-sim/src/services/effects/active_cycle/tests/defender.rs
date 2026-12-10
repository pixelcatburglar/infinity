//! Defender activation through dogmaIM and the real actor projectile registry.
//! A hostile native bomb flight supplies the threat; no activation markers or
//! cooldown records are manufactured by the test.
use super::*;
use infinity_core::consts::{CATEGORY_CHARGE, FLAG_CARGO, dogma::{EFFECT_DEFENDER_MISSILE_LAUNCHING, EFFECT_USE_MISSILES}};
use infinity_service::call::CallError;

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run serially"]
async fn defender_auto_acquires_bomb_and_keeps_sde_reactivation_delay() {
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = crate::tests::shared_sde(&db).await;
    let launcher = sde.types.iter().find(|ty| ty.published == Some(true)
        && ty.group_id == Some(crate::services::effects::defenders::GROUP_MISSILE_LAUNCHER_DEFENDER)).expect("Defender launcher").type_id;
    let charge = sde.types.iter().find(|ty| ty.published == Some(true) && ty.category_id == Some(CATEGORY_CHARGE)
        && ty.effects().iter().any(|row| row.effect_id == EFFECT_DEFENDER_MISSILE_LAUNCHING)
        && combat::targeting_charges::compatible_charge(&sde, launcher, ty.type_id)).expect("compatible Defender charge").type_id;
    let extra = [ShipItemSpec { type_id: charge, flag_id: FLAG_CARGO, quantity: 2, singleton: false, online: false, attributes: &[] }];
    let mut space = in_space(&db, &sde, launcher, EFFECT_USE_MISSILES, &[], &extra, nullsec_system(&sde), None).await;
    let mut enemy = in_space(&db, &sde, module_type(&sde, EFFECT_WARP_CORE_STABILIZER), EFFECT_WARP_CORE_STABILIZER,
        &[], &[], Some(space.system), Some(&space.client.world)).await;
    let result = crate::tests::catch_scenario(async {
        let (system, ship, module) = (space.system, space.fixture.ship, space.module);
        // The native projectile friendship policy uses the two pilots' live
        // corporation identities, as it does for ordinary combat flights.
        enemy.client.session.apply(vec![("corpid", Value::Int(2))]);
        enemy.client.world.set_online_session(enemy.fixture.character,
            infinity_core::session::OnlineSession::from_session(&enemy.client.session));
        crate::services::crimewatch::control::set_safety(&db, &space.client.world, space.fixture.character,
            crate::services::crimewatch::control::SafetyLevel::Full).await.expect("safety preference");
        combat::targeting_charges::load_ammo_core(&mut space.client, ship, vec![module],
            vec![space.fixture.items[1]], Some(ship)).await.expect("player loads Defender");
        let marker = { combat::state().reloading.get(&module).copied() };
        if let Some(marker) = marker {
            let deadline = infinity_core::time::unix_ms_from_filetime_ceil(marker);
            let now = space.client.world.with(system, |s| s.now_ms()).await.expect("actor");
            assert!(space.client.world.after(system, deadline.saturating_sub(now).max(0) as u64).await);
            combat::targeting_charges::tests::wait_marker(module, marker).await;
        }
        let args = activate_args(&space, &effect_name(&sde, EFFECT_USE_MISSILES));
        assert!(combat::targeting_charges::targets_of(space.fixture.character).is_empty());
        effects_fixture::dogma_call(&mut space.client, "Activate", &args).await.expect("untargeted Defender admission");
        until(&space.client.world, system, 5_000, || !combat::state().active.contains_key(&module)).await;
        assert_eq!(record(module), Record::None, "no threat means no accepted cooldown");
        let before = space.client.world.with(system, move |s| s.loaded_effective(ship, module).expect("loaded Defender").2).await.expect("actor");
        assert_eq!(before, 2, "no-target refusal spends no charge");
        let (_, bomb_type) = effects_fixture::bomb_types(&sde);
        let data = sde.types.get(bomb_type).expect("bomb type");
        let radius = data.attribute(infinity_core::consts::dogma::ATTR_EMP_FIELD_RANGE).expect("blast range");
        let enemy_ship = enemy.fixture.ship;
        let enemy_owner = enemy.fixture.character;
        let source = space.client.world.ball(system, enemy_ship).await.expect("hostile ship");
        let bomb = crate::services::effects::bombs::build_bomb(&source, enemy_owner, bomb_type, 1.0,
            data.mass.unwrap_or(1.0), data.radius.unwrap_or(1.0) as f32, None);
        let bomb_id = bomb.id;
        let (ended_tx, ended_rx) = tokio::sync::oneshot::channel();
        space.client.world.with(system, move |s| s.launch_bomb(bomb, [1.0, 0.0, 0.0], 60_000, radius,
            move |_, center| { let _ = ended_tx.send(center); })).await.expect("native hostile bomb flight");
        assert!(space.client.world.after(system, 1_100).await, "bomb launch reaches destiny");
        assert!(space.client.world.ball(system, bomb_id).await.is_some(), "hostile threat present");
        effects_fixture::dogma_call(&mut space.client, "Activate", &args).await.expect("automatic point defense");
        until(&space.client.world, system, 5_000, || matches!(record(module), Record::Running)).await;
        until(&space.client.world, system, 5_000, || matches!(record(module), Record::Cooling { .. })).await;
        let Some(&combat::ActiveCycle::Cooling { stopped, deadline }) = combat::state().active_cycles.get(&module) else { panic!("Defender cooling") };
        assert_eq!(deadline - stopped, 120_000, "real SDE Defender cooldown");
        let remaining = space.client.world.with(system, move |s| s.loaded_effective(ship, module).expect("remaining charge").2).await.expect("actor");
        assert_eq!(remaining, before - 1, "one actual interception launch");
        let Err(CallError::User { msg, .. }) = effects_fixture::dogma_call(&mut space.client, "Activate", &args).await else { panic!("cooling Defender admitted") };
        assert_eq!(msg, messages::MSG_MODULE_REACTIVATION_DELAYED);
        let end = tokio::time::timeout(std::time::Duration::from_secs(10), ended_rx).await.expect("interception terminal").expect("bomb callback");
        assert!(end.is_none(), "Defender destroys the hostile bomb before detonation");
    }).await;
    teardown(&db, enemy).await;
    teardown(&db, space).await;
    if let Err(panic) = result { std::panic::resume_unwind(panic); }
}
