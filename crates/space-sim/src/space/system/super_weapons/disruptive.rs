//! Disruptive-lance beam consequences on the shared timed runtime inputs.
//! Client `dbuff/const.py` collections 4, 6 and 2201 supply warp penalty,
//! jump/dock denial and remote-repair impedance. The published lancer policy
//! (eveonline.com/news/view/new-lancer-dreadnoughts) fixes incoming repairs at
//! 50%; duration is fitted dogma. Native Minimum/Maximum aggregation refreshes
//! deadlines without multiplying successive lance hits. State expires in the
//! system actor and does not survive removal or restart. Tether and capital
//! drive travel have no implemented consumer here.
use infinity_dogma::{runtime::DISRUPTIVE_LANCE_NAMESPACE, runtime::RuntimeReceiverKey, runtime::RuntimeSourceKey};
use crate::space::{dbuff::TimedRuntimeInput, System};
use infinity_sde::super_weapons::EFFECT_BEACON_TYPE;

/// Client dbuff.const.dbuffWarpPenalty.
const WARP_PENALTY: i32 = 4;
/// Client dbuff.const.dbuffDisallowJumpOrDock.
const JUMP_OR_DOCK: i32 = 6;
/// Client dbuff.const.dbuffRemoteRepairImpedance.
const REMOTE_REPAIR: i32 = 2201;
/// Published lancer policy: 50% reduction to incoming remote repair, as the
/// native PostPercent collection's operand (CCP New Lancer Dreadnoughts).
const REPAIR_PERCENT: f64 = -50.0;

pub(super) fn land(s: &mut System, ship: i64, module: i64, incarnation: u64, duration_ms: i64) {
    let expires_at_ms = s.now_ms().saturating_add(duration_ms);
    let receiver = RuntimeReceiverKey::Ship(ship);
    let source = RuntimeSourceKey { producer: DISRUPTIVE_LANCE_NAMESPACE, source_id: module, incarnation };
    s.land_runtime_inputs(&[(WARP_PENALTY, 1.0), (JUMP_OR_DOCK, 1.0), (REMOTE_REPAIR, REPAIR_PERCENT)]
        .map(|(collection_id, value)| TimedRuntimeInput { receiver, collection_id, source, value, expires_at_ms }));
}



/// The fitted module's item identity is free in the ball namespace. A beacon
/// is scene-only: no combat record, persistent generation or item mutation.
/// Token-fenced expiry cannot delete a later firing's replacement beacon.
pub(crate) fn beacon(s: &mut System, module: i64, source: &crate::space::Ball,
    point: infinity_core::vector::V3, lifetime_ms: i64) -> Option<i64> {
    let sde = s.sde()?;
    let ty = sde.types.get(EFFECT_BEACON_TYPE)?;
    let radius = ty.fit_attribute(infinity_core::consts::dogma::ATTR_RADIUS)? as f32;
    let slim = vec![
        ("groupID", marshal::Value::Int(i64::from(ty.group_id?))),
        ("categoryID", marshal::Value::Int(i64::from(ty.category_id?))),
    ];
    if s.contains(module) { s.remove_ball(module); }
    s.add_ship(crate::space::Ball {
        id: module, type_id: EFFECT_BEACON_TYPE, owner_id: source.owner_id,
        corp_id: source.corp_id, alliance_id: source.alliance_id, char_id: None,
        mode: crate::space::MODE_STOP, radius, signature_radius: None, mass: 0.0,
        max_vel: 0.0, agility: 1.0, speed_fraction: 0.0, pos: point, vel: [0.0; 3],
        old_pos: point, old_vel: [0.0; 3], segment_acceleration: None, goto: point,
        follow_id: 0, follow_range: 0.0, free: false, global: true, massive: false,
        interactive: false, warp: crate::space::WarpState::default(), last_ms: 0,
        interpolation_anchor_ms: 0, effect_stamp: 0, cloak: 0, cloak_until: 0,
        health: [1.0; 3], launcher: 0, slim,
    });
    let token = s.capture_ball(module)?;
    s.schedule_at(s.now_ms().saturating_add(lifetime_ms), move |s| {
        if s.ball_token_current(token) { s.remove_ball(module); }
    });
    Some(module)
}
