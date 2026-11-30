//! Current assembled-hull lifetime serials in `game.items.ship_assembly_id`.
//! A positive serial identifies one physical assembled hull lifetime and is
//! independent of owner, location, pilot, quantity and actor membership. It is
//! allocated once when a real hull is created, kept across dock/jump/boarding,
//! transfer, logout and escape, and cleared by repacking, demotion and recovery
//! custody. It is never copied to another row and never reused.
//! Transactions, authorization, notifications and World are caller concerns;
//! this module has no client protocol of its own.
use crate::Executor;

pub fn parse_id(value: Option<i64>) -> Result<Option<std::num::NonZeroI64>, crate::Error> {
    match value {
        None => Ok(None),
        Some(value) if value > 0 => Ok(std::num::NonZeroI64::new(value)),
        Some(value) => Err(crate::Error::Progress(anyhow::anyhow!("ship assembly serial {value} is not positive"))),
    }
}

/// Give every caller-proven assembled hull a fresh lifetime serial inside the
/// caller's creation transaction. Each ID must be an existing singleton
/// quantity-1 hull row with no brain or clone state and no current serial; an
/// existing serial is an invariant error, never an upsert. Empty input is a
/// no-op and duplicate input is refused.
pub async fn begin_new(ex: &(impl Executor + ?Sized), ids: &[i64]) -> Result<(), crate::Error> {
    if ids.is_empty() {
        return Ok(());
    }
    if ids.len() > 1 && ids.iter().collect::<std::collections::BTreeSet<_>>().len() != ids.len() {
        return Err(crate::Error::InvalidItemLockRequest("duplicate ship assembly id"));
    }
    let matched = ex.query(
        "UPDATE game.items \
         SET ship_assembly_id = nextval('game.ship_assembly_id_seq') \
         WHERE item_id = ANY($1) AND quantity = 1 AND singleton \
           AND jump_clone_id IS NULL AND brain_slot IS NULL \
           AND brain_activated_at IS NULL AND brain_expires_at IS NULL AND brain_effect_ids IS NULL \
           AND ship_assembly_id IS NULL \
         RETURNING item_id",
        &[&ids],
    ).await?;
    if matched.len() != ids.len() {
        return Err(crate::Error::InvalidItemLockRequest(
            "ship assembly requires every proven hull row to be a fresh singleton hull",
        ));
    }
    Ok(())
}

pub mod migration;

