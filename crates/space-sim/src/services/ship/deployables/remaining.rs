//! Remaining ordinary deployables use the existing cargo Drop admission.
//! Static gates come from startup components; positions and system limits are
//! checked under the shared placement gate. No recurring reads or second lifecycle.
use infinity_service::{call::CallError, identity::Identity};
use infinity_sde::space_components::remaining::{Behaviour, RemainingDefinition};
use std::sync::Arc;

pub(crate) fn kind(definition: &RemainingDefinition) -> &'static str {
    match definition.behaviour {
        Behaviour::MicroJump { .. } => super::KIND_MICRO_JUMP,
        Behaviour::ScanBlocker { .. } => super::KIND_SCAN_INHIBITOR,
        Behaviour::Observatory { .. } => super::KIND_OBSERVATORY,
    }
}

pub(super) async fn admit(db: &crate::db::Db, world: &Arc<crate::space::World>, sde: &infinity_sde::Sde,
    identity: &Identity, source_type: i32, definition: &RemainingDefinition) -> Result<[f64; 3], CallError> {
    let refused = super::operations::refused;
    if definition.suspect_when_deployed {
        use crate::services::crimewatch::{control::SafetyLevel, safety};
        let safety = safety::current(identity.char_id).map_err(|_| refused())?;
        safety::check(safety, SafetyLevel::Partial).map_err(|_| refused())?;
    }
    let (_, position) = super::cyno::admit(db, world, sde, identity, source_type, &definition.deploy).await?;
    let system = identity.system_id.ok_or_else(refused)?;
    let group = sde.types.get(source_type).and_then(|ty| ty.group_id).ok_or_else(refused)?;
    let maximum = definition.max_per_system;
    let abyss_blocked = definition.deploy.disallow_in_abyss;
    if !world.with(system, move |actor| {
        if abyss_blocked && actor.abyssal.is_some() { return false; }
        maximum.is_none_or(|maximum| (actor.balls().filter(|ball| {
            actor.deployable(ball.id).is_some()
                && actor.sde().and_then(|sde| sde.types.get(ball.type_id)).and_then(|ty| ty.group_id) == Some(group)
        }).count() as i64) < maximum)
    }).await.unwrap_or(false) { return Err(refused()); }
    if definition.wormhole_m > 0.0 {
        let radius = sde.types.get(source_type).and_then(|ty| ty.fit_attribute(infinity_core::consts::dogma::ATTR_RADIUS)).ok_or_else(refused)?;
        crate::services::exploration::generation::ensure_loaded(db, world, system).await?;
        if crate::services::exploration::scanning::wormhole_within(system, position, definition.wormhole_m + radius) { return Err(refused()); }
    }
    Ok(position)
}
