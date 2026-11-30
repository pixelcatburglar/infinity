//! Arrived-root automatic collection. The actor owns selection and towing;
//! this worker performs only actual inventory business operations, using the
//! shared NPC claim/taken-slice path or persistent movement. No pilot/session
//! is required and no theft or salvage is attempted.
use std::sync::Arc;
use {crate::{space::{World, system::{observers::BallToken, npc_wrecks::{NpcWreckAccess, NpcWreckLookup, NpcWreckOperation}}}, services::{inventory::{npc_loot, hold_storage}}}, infinity_storage::dao::items::loading::ItemQuery}; use infinity_service::call::CallError;
use infinity_core::consts::FLAG_CARGO;
pub(super) mod transfer;

/// Cancellation-safe handoff back to the exact deployment, including a future
/// dropped before its worker gets polled. The owning actor alone clears busy.
pub(crate) struct Completion {
    world: Arc<World>, system: i64, item: i64, deployment: i64, target: BallToken,
    outcome: Option<bool>,
}
impl Completion {
    pub(crate) fn new(world: Arc<World>, system: i64, item: i64, deployment: i64, target: BallToken) -> Self {
        Self { world, system, item, deployment, target, outcome: None }
    }
    /// Consume the complete guard so the deferred future owns its Drop, not
    /// merely a disjoint result field. `true` means a real capacity block.
    pub(crate) fn finish(mut self, outcome: Option<bool>) { self.outcome = outcome; }
}
impl Drop for Completion {
    fn drop(&mut self) {
        let (item, deployment, target, outcome) = (self.item, self.deployment, self.target, self.outcome);
        self.world.post(self.system, move |s| s.finish_automatic_tractor(item, deployment, target, outcome));
    }
}
pub(crate) async fn collect(world: &Arc<World>, system: i64, source: i64, deployment: i64, target: i64, token: BallToken) -> Result<bool, CallError> {
    let refused = || infinity_service::call::notify_error(infinity_core::messages::ITEM_NOT_AT_ORIGINAL_LOCATION);
    let captured = world.with(system, move |s| {
        if !s.ball_token_current(token) || !s.automatic_tractor_entitled(source, target) { return None; }
        let row = s.deployable(source)?;
        let tractor = row.tractor.as_ref()?;
        if row.deployment_id != deployment || row.lifecycle_owned() || !tractor.in_flight
            || row.current.expires_at <= infinity_core::time::filetime_now()
            || s.automatic_tractor_gap(source, target)? > tractor.definition.deploy.access_range_m { return None; }
        let owner = s.ball(source)?.owner_id;
        let empty = s.ball(target)?.slim.iter().any(|(key, value)| *key == "isEmpty" && *value == marshal::Value::Bool(true));
        let family = tractor.family;
        Some((owner, s.capture_ball(source)?, family, empty))
    }).await.flatten().ok_or_else(refused)?;
    let (owner, source_token, family, empty) = captured;
    if empty && family == crate::lua::content::fields_deployables::tractor::TargetFamily::Loot { return Ok(false); }
    let access = NpcWreckAccess::Deployable { source, deployment, token: source_token };
    let lookup = world.with(system, { let access = access.clone(); move |s| s.npc_tractor_view(&access, target) }).await;
    match lookup {
        Some(NpcWreckLookup::Ready(view)) => {
            let mut blocked = false;
            for candidate in view.items {
                let root = infinity_service::items::load_items(world.db(), world.sde(), ItemQuery::Id(source)).await.map_err(infinity_service::call::db_err)?.pop().ok_or_else(refused)?;
                let room = hold_storage::deployable_room(world.db(), world.sde(), source, root.type_id).await?;
                let quantity = room.units(world.sde(), FLAG_CARGO, candidate.type_id, candidate.singleton, candidate.quantity)?;
                if quantity < candidate.quantity { blocked = true; }
                if quantity == 0 { continue; }
                let access = access.clone();
                let claimed = world.with(system, move |s| {
                    let NpcWreckLookup::Ready(fresh) = s.npc_tractor_view(&access, target) else { return None; };
                    if !s.ball_token_current(token) { return None; }
                    match s.claim_npc_wreck(&fresh.identity, access, NpcWreckOperation::Take {
                        item: candidate.item_id, quantity, character: owner, destination: source,
                    }) { NpcWreckLookup::Ready(guard) => Some(guard), _ => None }
                }).await.flatten().ok_or_else(refused)?;
                npc_loot::tractor::take_to_deployable(world, system, source, deployment, owner, claimed).await?;
            }
            Ok(blocked)
        }
        Some(NpcWreckLookup::Absent) => transfer::persistent(world, system, source, deployment, owner, target, token, family).await,
        _ => Err(refused()),
    }
}
