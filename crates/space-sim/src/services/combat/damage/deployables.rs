//! First-lethal settlement for one Mobile deployable.
use std::sync::Arc;
use crate::db::Db;
use infinity_service::call::{db_err, CallError};
use crate::space::World;

/// One first lethal deployable uses the shared terminal, not ship loss.
/// Cynosural roots write a canonical driverless report in that same transaction.
pub(super) async fn settle_deployable_loss(
    db: Db, world: Arc<World>, system: i64, snapshot: Arc<crate::space::combat::FirstLethalSnapshot>,
) -> Result<(), CallError> {
    // The lethal terminal reservation runs in the market order: the lock
    // covers exactly this fresh actor turn and is released (admitted or
    // refused) before any durable read or the terminal body executes.
    let admitted = {
        let _market = infinity_economy::market::lock().await;
        world.with(system, {
            let item = snapshot.item_id;
            move |actor| {
                let deployment = actor.deployable(item)?.deployment_id;
                actor.claim_destroyed(item, deployment)
            }
        }).await.flatten()
    };
    let Some(admission) = admitted else { return Err(CallError::Internal(anyhow::anyhow!("deployable lethal claim is absent"))); };
    let row = infinity_storage::dao::items::space_items::get(&db, snapshot.item_id).await.map_err(db_err)?
        .ok_or_else(|| CallError::Internal(anyhow::anyhow!("deployable lifecycle is absent")))?;
    let versions = infinity_storage::dao::items::positions::versions(&db, &[snapshot.item_id], system).await.map_err(db_err)?;
    let position_version = versions.get(&snapshot.item_id).filter(|token| !token.is_empty()).cloned()
        .ok_or_else(|| CallError::Internal(anyhow::anyhow!("deployable position is absent")))?;
    let fact = crate::services::ship::deployables::terminal::TerminalFact {
        deployment_id: admission.deployment_id, item_id: snapshot.item_id, operation_revision: admission.operation,
        format_version: infinity_storage::dao::items::space_items::TERMINAL_FORMAT_VERSION, terminal_kind: "Destroyed".into(),
        type_id: snapshot.kind.map(i64::from).unwrap_or(0), source_owner_id: snapshot.owner_id, source_location_id: system,
        source_flag_id: 0, policy_namespace: row.policy_namespace, policy_version: row.policy_version,
        occurred_at: snapshot.lethal_at, actor_character_id: None, destination_owner_id: None,
            destination_location_id: None, destination_flag_id: None, expected_expires_at: None, cargo: Vec::new(), can: None,
        report: snapshot.kind.filter(|kind| world.sde().space_components.cyno(*kind).is_some())
            .map(|_| crate::services::crimewatch::asset_report::Report::capture(&snapshot)),
    };
    let reserved = crate::services::ship::deployables::terminal::Reservation {
        fact, saved_revision: admission.saved_revision, expected_epoch: admission.epoch,
        phase: admission.current.phase.into(), expires_at: admission.current.expires_at,
        saved: admission.saved, current: admission.current, combat_token: admission.combat,
        capture: admission.capture, generation: admission.field, position_version,
    };
    match crate::services::ship::deployables::terminal::owner::run_candidate(&db, &world, world.sde(), reserved).await {
        Ok(crate::services::ship::deployables::terminal::Outcome::Committed) => Ok(()),
        Ok(_) | Err(_) => Err(CallError::Internal(anyhow::anyhow!("deployable destruction is unresolved"))),
    }
}
