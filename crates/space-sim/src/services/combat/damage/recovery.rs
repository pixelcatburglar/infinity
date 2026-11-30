//! Repair loss-transaction proof over every original member.
//! The repairable-ship DAO supplies the data. This module does not speak a
//! client protocol, settle the loss again, or send a notification.

use super::{Db}; use infinity_service::call::{CallError, db_err};

/// Reconcile against every original member, never against a withdrawn ID.
pub(super) async fn recovery_proof(
    db: &Db, source: &infinity_storage::dao::repairable_ship::LossSource,
) -> Result<(bool, bool), CallError> {
    use infinity_storage::dao::repairable_ship::{SourceKind, Status};
    let proof = infinity_storage::dao::repairable_ship::source_proof(db, source).await.map_err(db_err)?;
    let Some(group) = proof.group else {
        return Ok((proof.physical.is_none(), proof.physical.as_ref() == Some(&source.shape)));
    };
    let expected_loss = (source.kind == SourceKind::PilotedShip).then_some(source.shape.item.get());
    if group.kind != source.kind || group.beneficiary != source.beneficiary || group.shape != source.shape
        || group.system != source.system || group.occurred_at != source.lethal_at
        || group.position != source.sampled_position.map(Some) || group.loss_id != expected_loss
        || proof.members.is_empty() {
        return Ok((false, false));
    }
    let ids: Vec<_> = proof.members.iter().map(|member| member.item).collect();
    let unique: std::collections::BTreeSet<_> = ids.iter().copied().collect();
    if unique.len() != ids.len() { return Ok((false, false)); }
    let physical = infinity_storage::dao::items::repairable_ship::capture_many(db, &ids).await.map_err(db_err)?;
    let rows: std::collections::BTreeMap<_, _> = physical.iter().map(|row| (row.item, row)).collect();
    for member in &proof.members {
        if member.group != group.id || member.original_owner != source.beneficiary { return Ok((false, false)); }
        if Status::ACTIVE.contains(&member.status) {
            let Some(row) = rows.get(&member.item) else { return Ok((false, false)) };
            if row.owner != infinity_core::consts::NPC_CORP_INTERBUS || row.location != group.id.get()
                || row.type_id != member.type_id || row.flag != member.flag || row.quantity != member.quantity
                || row.singleton != member.singleton || row.brain_slot.is_some() || row.jump_clone.is_some()
                || row.assembly.is_some() || member.withdrawn_item.is_some() { return Ok((false, false)); }
            if row.item == source.shape.item && (row.x != source.shape.x || row.y != source.shape.y || row.z != source.shape.z) {
                return Ok((false, false));
            }
        } else {
            if rows.contains_key(&member.item) { return Ok((false, false)); }
            match member.status {
                Status::Withdrawn if member.withdrawn_item.is_some_and(|new| new != member.item) => {}
                Status::Abandoned | Status::Expired if member.withdrawn_item.is_none() => {}
                _ => return Ok((false, false)),
            }
        }
    }
    if !unique.contains(&source.shape.item) && proof.physical.is_some() { return Ok((false, false)); }
    Ok((true, false))
}
