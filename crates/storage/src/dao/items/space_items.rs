//! Durable lifecycle rows for published mobile warp disruptors.
//! The physical item stays in `game.items`; this row records one deployment's
//! phase, expiry and terminal reservation. Receipts survive deletion of both.
//! Authorization, field publication and combat belong to the owning service.
use crate::Executor;
use serde_json::Value;
use tokio_postgres::Row;

/// Typed format of one immutable pending envelope and its matching receipt.
pub const TERMINAL_FORMAT_VERSION: i32 = 1;

/// One durable deployment linked to its physical singleton.
#[derive(Clone, Debug)]
pub struct SpaceItem {
    pub item_id: i64,
    pub deployment_id: i64,
    pub kind: String,
    pub phase: String,
    pub deployed_at: i64,
    pub phase_started_at: i64,
    pub phase_ready_at: i64,
    pub expires_at: i64,
    pub last_interaction_at: i64,
    pub revision: i64,
    pub terminal_epoch: i64,
    pub policy_namespace: String,
    pub policy_version: String,
    pub pending_terminal: Option<Value>,
    pub field_radius_m: f64,
    pub anchor_delay_ms: i64,
    pub decay_seconds: i64,
}

impl SpaceItem {
    fn from_row(row: &Row) -> Result<Self, crate::Error> {
        let pending_terminal = row.get::<_, Option<String>>("pending_terminal").map(|text| serde_json::from_str(&text).map_err(|error| crate::Error::Progress(anyhow::anyhow!("space item pending terminal: {error}")))).transpose()?;
        Ok(Self {
            item_id: row.get("item_id"),
            deployment_id: row.get("deployment_id"),
            kind: row.get("kind"),
            phase: row.get("phase"),
            deployed_at: row.get("deployed_at"),
            phase_started_at: row.get("phase_started_at"),
            phase_ready_at: row.get("phase_ready_at"),
            expires_at: row.get("expires_at"),
            last_interaction_at: row.get("last_interaction_at"),
            revision: row.get("revision"),
            terminal_epoch: row.get("terminal_epoch"),
            policy_namespace: row.get("policy_namespace"),
            policy_version: row.get("policy_version"),
            pending_terminal,
            field_radius_m: row.get("field_radius_m"),
            anchor_delay_ms: row.get("anchor_delay_ms"),
            decay_seconds: row.get("decay_seconds"),
        })
    }
}

const STATE_COLUMNS: &str = "item_id, deployment_id, kind, phase, deployed_at, phase_started_at, phase_ready_at, expires_at, last_interaction_at, revision, terminal_epoch, policy_namespace, policy_version, field_radius_m, anchor_delay_ms, decay_seconds";
const STATE_SELECT: &str = "item_id, deployment_id, kind, phase, deployed_at, phase_started_at, phase_ready_at, expires_at, last_interaction_at, revision, terminal_epoch, policy_namespace, policy_version, pending_terminal::text AS pending_terminal, field_radius_m, anchor_delay_ms, decay_seconds";

/// Insert the only lifecycle row a Drop may create. A second insert is a miss.
pub async fn insert(ex: &(impl Executor + ?Sized), row: &SpaceItem) -> Result<bool, crate::Error> {
    let pending_terminal = row.pending_terminal.as_ref().map(serde_json::to_string).transpose().map_err(|error| crate::Error::Progress(anyhow::anyhow!("space item pending terminal: {error}")))?;
    Ok(ex.execute(
        &format!("INSERT INTO game.space_item_state ({STATE_COLUMNS}, pending_terminal) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$15,$16,$17,$14::text::jsonb) ON CONFLICT DO NOTHING"),
        &[&row.item_id, &row.deployment_id, &row.kind, &row.phase, &row.deployed_at, &row.phase_started_at, &row.phase_ready_at, &row.expires_at, &row.last_interaction_at, &row.revision, &row.terminal_epoch, &row.policy_namespace, &row.policy_version, &pending_terminal, &row.field_radius_m, &row.anchor_delay_ms, &row.decay_seconds],
    ).await? == 1)
}

pub async fn lock(ex: &(impl Executor + ?Sized), item_id: i64) -> Result<Option<SpaceItem>, crate::Error> {
    ex.query_opt(&format!("SELECT {STATE_SELECT} FROM game.space_item_state WHERE item_id = $1 FOR UPDATE"), &[&item_id]).await?.as_ref().map(SpaceItem::from_row).transpose()
}

/// Advance one exact unprepared lifecycle before a delayed prepare can claim the old epoch.
/// Source owner, location and type stay part of the proof; a pending envelope is never fenced.
pub async fn fence_unprepared(
    ex: &(impl Executor + ?Sized), item_id: i64, deployment_id: i64, saved_revision: i64, epoch: i64, next_epoch: i64,
    phase: &str, owner_id: i64, location_id: i64, type_id: i32,
) -> Result<bool, crate::Error> {
    Ok(ex.query_opt(
        "UPDATE game.space_item_state AS state SET terminal_epoch = $5 FROM game.items AS item WHERE state.item_id = item.item_id AND state.item_id = $1 AND state.deployment_id = $2 AND state.revision = $3 AND state.terminal_epoch = $4 AND state.terminal_epoch < $5 AND state.phase = $6 AND state.pending_terminal IS NULL AND item.owner_id = $7 AND item.location_id = $8 AND item.type_id = $9 AND item.singleton AND item.quantity = 1 RETURNING state.item_id",
        &[&item_id, &deployment_id, &saved_revision, &epoch, &next_epoch, &phase, &owner_id, &location_id, &type_id],
    ).await?.is_some())
}

pub async fn get(ex: &(impl Executor + ?Sized), item_id: i64) -> Result<Option<SpaceItem>, crate::Error> {
    ex.query_opt(&format!("SELECT {STATE_SELECT} FROM game.space_item_state WHERE item_id = $1"), &[&item_id]).await?.as_ref().map(SpaceItem::from_row).transpose()
}
/// Read the lifecycle row owned by one durable deployment identity.
pub async fn by_deployment(ex: &(impl Executor + ?Sized), deployment_id: i64) -> Result<Option<SpaceItem>, crate::Error> {
    ex.query_opt(&format!("SELECT {STATE_SELECT} FROM game.space_item_state WHERE deployment_id = $1"), &[&deployment_id]).await?.as_ref().map(SpaceItem::from_row).transpose()
}
/// Whether any of the supplied items already owns a lifecycle row.
pub async fn any_state(ex: &(impl Executor + ?Sized), ids: &[i64]) -> Result<bool, crate::Error> {
    Ok(ex.query_opt("SELECT 1 FROM game.space_item_state WHERE item_id = ANY($1) LIMIT 1", &[&ids]).await?.is_some())
}
/// Read lifecycle identities for the inspected ancestry, without scanning the system.
pub async fn by_items(ex: &(impl Executor + ?Sized), ids: &[i64]) -> Result<Vec<SpaceItem>, crate::Error> {
    if ids.is_empty() { return Ok(Vec::new()); }
    ex.query(&format!("SELECT {STATE_SELECT} FROM game.space_item_state WHERE item_id = ANY($1)"), &[&ids]).await?
        .iter().map(SpaceItem::from_row).collect()
}
/// Read every lifecycle whose canonical physical item is in this system.
pub async fn in_system(ex: &(impl Executor + ?Sized), system_id: i64) -> Result<Vec<SpaceItem>, crate::Error> {
    let query = format!("SELECT {STATE_SELECT} FROM (SELECT s.* FROM game.space_item_state s JOIN game.items i ON i.item_id = s.item_id WHERE i.location_id = $1) AS scoped ORDER BY item_id");
    ex.query(&query, &[&system_id]).await?.iter().map(SpaceItem::from_row).collect()
}
/// One page of canonical lifecycle rows after `after_item`, ordered by item.
/// Startup uses it once; it does not scan on a tick.
pub async fn page_after(ex: &(impl Executor + ?Sized), after_item: i64, limit: i64) -> Result<Vec<SpaceItem>, crate::Error> {
    let query = format!("SELECT {STATE_SELECT} FROM game.space_item_state WHERE item_id > $1 ORDER BY item_id LIMIT $2");
    ex.query(&query, &[&after_item, &limit]).await?.iter().map(SpaceItem::from_row).collect()
}


/// Advance one exact unclaimed revision and epoch into the next phase.
/// `next_revision` is the caller's checked value; SQL does not add one itself.
pub async fn advance_phase(
    ex: &(impl Executor + ?Sized), item_id: i64, deployment_id: i64, revision: i64, next_revision: i64, epoch: i64,
    phase: &str, phase_started_at: i64, phase_ready_at: i64, expires_at: i64, last_interaction_at: i64,
) -> Result<bool, crate::Error> {
    Ok(ex.execute(
        "UPDATE game.space_item_state SET phase = $7, phase_started_at = $8, phase_ready_at = $9, expires_at = $10, last_interaction_at = $11, revision = $4 WHERE item_id = $1 AND deployment_id = $2 AND revision = $3 AND revision < $4 AND terminal_epoch = $5 AND pending_terminal IS NULL AND $6::bigint = $6",
        &[&item_id, &deployment_id, &revision, &next_revision, &epoch, &epoch, &phase, &phase_started_at, &phase_ready_at, &expires_at, &last_interaction_at],
    ).await? == 1)
}

/// Materialize one captured lifecycle projection from its acknowledged revision
/// to the actor's current one. The saved phase and expiry are part of the CAS so
/// a moved root is a miss, never a partial write.
pub async fn materialize_lifecycle(
    ex: &(impl Executor + ?Sized), item_id: i64, deployment_id: i64,
    saved_revision: i64, next_revision: i64, epoch: i64,
    saved_phase: &str, saved_expires_at: i64, phase: &str,
    phase_started_at: i64, phase_ready_at: i64, expires_at: i64, last_interaction_at: i64,
) -> Result<bool, crate::Error> {
    Ok(ex.execute(
        "UPDATE game.space_item_state SET phase = $8, phase_started_at = $9, phase_ready_at = $10, expires_at = $11, last_interaction_at = $12, revision = $4 WHERE item_id = $1 AND deployment_id = $2 AND revision = $3 AND revision < $4 AND terminal_epoch = $5 AND phase = $6 AND expires_at = $7 AND pending_terminal IS NULL",
        &[&item_id, &deployment_id, &saved_revision, &next_revision, &epoch, &saved_phase, &saved_expires_at, &phase, &phase_started_at, &phase_ready_at, &expires_at, &last_interaction_at],
    ).await? == 1)
}

/// Store one exact pending envelope and CAS saved revision plus epoch to the reserved operation.
pub async fn claim_pending(
    ex: &(impl Executor + ?Sized), item_id: i64, deployment_id: i64, saved_revision: i64, operation_revision: i64, epoch: i64, next_epoch: i64,
    phase: &str, policy_namespace: &str, policy_version: &str, pending: &Value,
) -> Result<bool, crate::Error> {
    let pending = serde_json::to_string(pending).map_err(|error| crate::Error::Progress(anyhow::anyhow!("space item pending terminal: {error}")))?;
    Ok(ex.execute(
        "UPDATE game.space_item_state SET pending_terminal = $10::text::jsonb, terminal_epoch = $6, revision = $4 WHERE item_id = $1 AND deployment_id = $2 AND revision = $3 AND revision < $4 AND terminal_epoch = $5 AND terminal_epoch < $6 AND phase = $7 AND policy_namespace = $8 AND policy_version = $9 AND pending_terminal IS NULL",
        &[&item_id, &deployment_id, &saved_revision, &operation_revision, &epoch, &next_epoch, &phase, &policy_namespace, &policy_version, &pending],
    ).await? == 1)
}

/// Advance only the execution epoch of one exact outstanding envelope.
/// The pending bytes and operation revision stay immutable.
pub async fn advance_epoch(
    ex: &(impl Executor + ?Sized), item_id: i64, deployment_id: i64, operation_revision: i64, epoch: i64, next_epoch: i64, pending: &Value,
) -> Result<bool, crate::Error> {
    let pending = serde_json::to_string(pending).map_err(|error| crate::Error::Progress(anyhow::anyhow!("space item pending terminal: {error}")))?;
    Ok(ex.execute(
        "UPDATE game.space_item_state SET terminal_epoch = $5 WHERE item_id = $1 AND deployment_id = $2 AND revision = $3 AND terminal_epoch = $4 AND terminal_epoch < $5 AND pending_terminal = $6::text::jsonb",
        &[&item_id, &deployment_id, &operation_revision, &epoch, &next_epoch, &pending],
    ).await? == 1)
}

/// Clear one exact outstanding envelope and publish the fenced epoch and revision.
pub async fn clear_pending(
    ex: &(impl Executor + ?Sized), item_id: i64, deployment_id: i64, operation_revision: i64, epoch: i64, next_epoch: i64, fenced_revision: i64, pending: &Value,
) -> Result<bool, crate::Error> {
    let pending = serde_json::to_string(pending).map_err(|error| crate::Error::Progress(anyhow::anyhow!("space item pending terminal: {error}")))?;
    Ok(ex.execute(
        "UPDATE game.space_item_state SET pending_terminal = NULL, terminal_epoch = $5, revision = $6 WHERE item_id = $1 AND deployment_id = $2 AND revision = $3 AND revision < $6 AND terminal_epoch = $4 AND terminal_epoch < $5 AND pending_terminal = $7::text::jsonb",
        &[&item_id, &deployment_id, &operation_revision, &epoch, &next_epoch, &fenced_revision, &pending],
    ).await? == 1)
}

/// Delete one locked lifecycle row during terminal reclamation of a leased room.
pub async fn delete_reclaimed(
    ex: &(impl Executor + ?Sized), item_id: i64, deployment_id: i64,
) -> Result<bool, crate::Error> {
    Ok(ex.execute(
        "DELETE FROM game.space_item_state WHERE item_id = $1 AND deployment_id = $2",
        &[&item_id, &deployment_id],
    ).await? == 1)
}

/// Delete one exact claimed lifecycle. The pending bytes and epoch are part of the CAS.
pub async fn delete_claimed(
    ex: &(impl Executor + ?Sized), item_id: i64, deployment_id: i64, operation_revision: i64, epoch: i64, pending: &Value,
) -> Result<bool, crate::Error> {
    let pending = serde_json::to_string(pending).map_err(|error| crate::Error::Progress(anyhow::anyhow!("space item pending terminal: {error}")))?;
    Ok(ex.query_opt(
        "DELETE FROM game.space_item_state WHERE item_id = $1 AND deployment_id = $2 AND revision = $3 AND terminal_epoch = $4 AND pending_terminal = $5::text::jsonb RETURNING item_id",
        &[&item_id, &deployment_id, &operation_revision, &epoch, &pending],
    ).await?.is_some())
}

/// Historical proof that terminal T committed. No update or delete is exposed.
#[derive(Clone, Debug, PartialEq)]
pub struct TerminalReceipt {
    pub deployment_id: i64,
    pub item_id: i64,
    pub operation_revision: i64,
    pub format_version: i32,
    pub terminal_kind: String,
    pub type_id: i64,
    pub source_owner_id: i64,
    pub source_location_id: i64,
    pub source_flag_id: i64,
    pub policy_namespace: String,
    pub policy_version: String,
    pub occurred_at: i64,
    pub actor_character_id: Option<i64>,
    pub destination_owner_id: Option<i64>,
    pub destination_location_id: Option<i64>,
    pub destination_flag_id: Option<i64>,
    pub expected_expires_at: Option<i64>,
    /// Frozen evidence of the subtree this terminal moved or destroyed: each
    /// child line and the spawned can's durable identity. `None` only for a
    /// terminal whose root had no cargo plan (older receipts decode `NULL`).
    pub cargo_evidence: Option<Value>,
}

impl TerminalReceipt {
    fn from_row(row: &Row) -> Result<Self, crate::Error> {
        let cargo_evidence = row.get::<_, Option<String>>("cargo_evidence")
            .map(|text| serde_json::from_str(&text).map_err(|error| crate::Error::Progress(anyhow::anyhow!("terminal cargo evidence: {error}")))).transpose()?;
        Ok(Self {
            deployment_id: row.get("deployment_id"),
            item_id: row.get("item_id"),
            operation_revision: row.get("operation_revision"),
            format_version: row.get("format_version"),
            terminal_kind: row.get("terminal_kind"),
            type_id: row.get("type_id"),
            source_owner_id: row.get("source_owner_id"),
            source_location_id: row.get("source_location_id"),
            source_flag_id: row.get("source_flag_id"),
            policy_namespace: row.get("policy_namespace"),
            policy_version: row.get("policy_version"),
            occurred_at: row.get("occurred_at"),
            actor_character_id: row.get("actor_character_id"),
            destination_owner_id: row.get("destination_owner_id"),
            destination_location_id: row.get("destination_location_id"),
            destination_flag_id: row.get("destination_flag_id"),
            expected_expires_at: row.get("expected_expires_at"),
            cargo_evidence,
        })
    }
}

const RECEIPT_COLUMNS: &str = "deployment_id, item_id, operation_revision, format_version, terminal_kind, type_id, source_owner_id, source_location_id, source_flag_id, policy_namespace, policy_version, occurred_at, actor_character_id, destination_owner_id, destination_location_id, destination_flag_id, expected_expires_at, cargo_evidence";
const RECEIPT_SELECT: &str = "deployment_id, item_id, operation_revision, format_version, terminal_kind, type_id, source_owner_id, source_location_id, source_flag_id, policy_namespace, policy_version, occurred_at, actor_character_id, destination_owner_id, destination_location_id, destination_flag_id, expected_expires_at, cargo_evidence::text AS cargo_evidence";

pub async fn insert_receipt(ex: &(impl Executor + ?Sized), row: &TerminalReceipt) -> Result<bool, crate::Error> {
    let cargo_evidence = row.cargo_evidence.as_ref().map(serde_json::to_string)
        .transpose().map_err(|error| crate::Error::Progress(anyhow::anyhow!("terminal cargo evidence: {error}")))?;
    Ok(ex.execute(
        &format!("INSERT INTO game.deployable_terminal_receipts ({RECEIPT_COLUMNS}) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17,$18::text::jsonb)"),
        &[&row.deployment_id, &row.item_id, &row.operation_revision, &row.format_version, &row.terminal_kind, &row.type_id, &row.source_owner_id, &row.source_location_id, &row.source_flag_id, &row.policy_namespace, &row.policy_version, &row.occurred_at, &row.actor_character_id, &row.destination_owner_id, &row.destination_location_id, &row.destination_flag_id, &row.expected_expires_at, &cargo_evidence],
    ).await? == 1)
}

/// Read one receipt without requiring its lifecycle row or physical root.
pub async fn receipt(ex: &(impl Executor + ?Sized), deployment_id: i64) -> Result<Option<TerminalReceipt>, crate::Error> {
    ex.query_opt(&format!("SELECT {RECEIPT_SELECT} FROM game.deployable_terminal_receipts WHERE deployment_id = $1"), &[&deployment_id]).await?.as_ref().map(TerminalReceipt::from_row).transpose()
}

/// Next deployment identity. The sequence never reuses a value.
pub async fn next_deployment_id(ex: &(impl Executor + ?Sized)) -> Result<i64, crate::Error> {
    let row = ex.query_one("SELECT nextval('game.space_item_deployment_id_seq') AS deployment_id", &[]).await?;
    Ok(row.get("deployment_id"))
}

/// Collect one exact, unclaimed physical root. The caller holds its complete
/// subtree and destination locks; the receipt and item move share this transaction.
pub async fn collect(
    ex: &(impl Executor + ?Sized), state: &SpaceItem, receipt: &TerminalReceipt,
) -> Result<bool, crate::Error> {
    let deleted = ex.execute(
        "DELETE FROM game.space_item_state WHERE item_id=$1 AND deployment_id=$2 AND kind=$3 \
         AND phase=$4 AND revision=$5 AND terminal_epoch=$6 AND expires_at=$7 \
         AND policy_namespace=$8 AND policy_version=$9 AND pending_terminal IS NULL",
        &[&state.item_id, &state.deployment_id, &state.kind, &state.phase, &state.revision,
          &state.terminal_epoch, &state.expires_at, &state.policy_namespace, &state.policy_version]).await?;
    if deleted != 1 { return Ok(false); }
    if !insert_receipt(ex, receipt).await? { return Ok(false); }
    ex.execute("DELETE FROM game.loot_rights WHERE root_item_id=$1", &[&state.item_id]).await?;
    Ok(true)
}

#[cfg(test)]
mod tests;
