//! Shared real actor entry used by fuel consumer scenarios.
use crate::{space::{Ball, WarpState, World, MODE_STOP}, services::{combat::Ctx, fit::Fit}};

pub(super) async fn add_ship(world: &World, system: i64, ship: i64, owner: i64, ship_type: i32) {
    let ball = Ball { id: ship, type_id: ship_type, owner_id: owner, corp_id: 1, alliance_id: -1, char_id: Some(owner), signature_radius: None, mode: MODE_STOP, radius: 1.0, mass: 1e6, max_vel: 0.0, agility: 1.0, speed_fraction: 0.0, pos: [0.0; 3], vel: [0.0; 3], old_pos: [0.0; 3], old_vel: [0.0; 3], segment_acceleration: None, goto: [0.0; 3], follow_id: 0, follow_range: 0.0, free: false, global: false, massive: false, interactive: false, warp: WarpState::default(), last_ms: 0, interpolation_anchor_ms: 0, effect_stamp: 0, cloak: 0, cloak_until: 0, health: [1.0; 3], launcher: 0, slim: Vec::new() };
    world.add_ship(system, ball).await.unwrap();
}

pub(super) async fn install(cx: &Ctx, mut fit: Fit, ship_type: i32) -> u64 {
    add_ship(&cx.world, cx.system_id, cx.ship_id, cx.char_id, ship_type).await;
    fit.cycle_cargo = crate::space::combat::cargo::seed(&cx.db, cx.world.sde(), cx.ship_id).await.unwrap();
    let condition = crate::services::combat::prepare_condition_with_fit(&cx.db, cx.ship_id, &fit.dogma).await.unwrap().into_condition();
    let ship = cx.ship_id;
    cx.world.with(cx.system_id, move |s| {
        s.install_condition(ship, condition, fit);
        s.combat_membership_generation(ship).unwrap()
    }).await.unwrap()
}
