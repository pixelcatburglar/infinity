//! Shared NPC taken-slice materialization, movement and durable receipt.
//! Inventory and offline collectors use the same admitted actor claim and
//! item transaction; no untouched transient loot is persisted.
use super::*;
use infinity_storage::Executor;
use infinity_storage::dao::items::parent_locks::LockedItems;
use super::super::destination::Destination;

pub(in crate::services::inventory) async fn materialize_taken(ex: &(impl Executor + ?Sized), sde: &infinity_sde::Sde, claim: &NpcWreckClaim, taken: &Item) -> Result<Option<Item>, CallError> {
    let receipt = claim.receipt().ok_or_else(denied)?;
    let key = receipt.source_key().as_str().to_owned();
    crate::dao::progress::fence_source(ex, &key).await.map_err(db_err)?;
    if let Some(stored) = crate::dao::progress::source(ex, "business", &key).await.map_err(db_err)? {
        if !crate::progress::receipt_matches(&stored, &receipt.source_key(), receipt.event())? {
            return Err(CallError::Internal(anyhow::anyhow!("npc loot receipt payload mismatch")));
        }
        return Ok(None);
    }
    let stored = infinity_storage::dao::items::npc_loot::insert_taken_slice(ex, &game_item(taken)).await.map_err(db_err)?;
    infinity_service::items::enrich_item(sde, stored).map(Some)
        .ok_or_else(|| CallError::Internal(anyhow::anyhow!("npc loot slice type missing from SDE")))
}

#[allow(clippy::too_many_arguments)]
pub(in crate::services::inventory) async fn move_taken(ex: &(impl Executor + ?Sized), sde: &Arc<infinity_sde::Sde>, outbox: &mut Outbox<MoveEffect>, slice: &Item,
    destination: &Destination, locks: &LockedItems<'_>, audience: Option<&super::super::notifications::ResolvedAudience>,
    actor: i64, claim: &NpcWreckClaim, compressed: bool) -> Result<Option<i64>, CallError> {
    let moved = if compressed {
        Some(super::super::movement::auto_compression::move_compressed(ex, sde, outbox, slice, destination, None,
            super::super::destination::Custody::Preserve, locks, audience, actor).await?)
    } else {
        super::super::movement::move_core(ex, sde, outbox, slice, destination, None,
            super::super::destination::Custody::Preserve, locks, None, audience, actor).await?
    };
    if moved.is_some() {
        let receipt = claim.receipt().ok_or_else(denied)?;
        if claim.taken().first().is_some_and(|first| first.item_id == slice.item_id) {
            outbox.event_from(receipt.source_key(), receipt.event().clone());
        } else {
            outbox.event(crate::lua::events::GameEvent::ItemsMoved {
                char_id: actor, item_id: slice.item_id, from_location_id: slice.location_id,
                to_location_id: destination.location, quantity: slice.quantity,
            });
        }
    }
    Ok(moved)
}
