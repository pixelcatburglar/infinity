//! Shared fitted space-child ball construction.
use infinity_core::consts::dogma::{ATTR_AGILITY, ATTR_MASS, ATTR_MAX_VELOCITY, ATTR_SIGNATURE_RADIUS};
use infinity_service::call::CallError;
use infinity_dogma::Key;
use crate::space::{Ball, MODE_STOP, WarpState};

pub(super) fn owned_child(fit: &infinity_dogma::Evaluator, key: Key, id: i64, type_id: i32, owner: i64, affiliation: (i64, i64), pos: [f64; 3], health: [f64; 3]) -> Result<Ball, CallError> {
    let data = fit.sde().types.get(type_id).ok_or_else(|| CallError::Internal(anyhow::anyhow!("space child type missing from SDE")))?;
    let now = infinity_core::time::now_ms();
    Ok(Ball {
        id, type_id, owner_id: owner,
        corp_id: affiliation.0, alliance_id: affiliation.1, char_id: None, mode: MODE_STOP,
        radius: data.radius.unwrap_or(0.0) as f32,
        signature_radius: Some(fit.value(key, ATTR_SIGNATURE_RADIUS)),
        mass: fit.value(key, ATTR_MASS), max_vel: fit.value(key, ATTR_MAX_VELOCITY) as f32,
        agility: fit.value(key, ATTR_AGILITY) as f32, speed_fraction: 0.0,
        pos, vel: [0.0; 3], old_pos: pos, old_vel: [0.0; 3],
        segment_acceleration: None, goto: [0.0; 3], follow_id: 0, follow_range: 0.0,
        free: true, global: false, massive: true, interactive: false,
        warp: WarpState::default(), last_ms: now,
        interpolation_anchor_ms: now, effect_stamp: 0, cloak: 0, cloak_until: 0,
        health, launcher: 0, slim: Vec::new(),
    })
}
