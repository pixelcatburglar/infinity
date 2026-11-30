//! Startup projection of native wreck group, race and explicit type mappings.
//! No direct client mirror; combat uses `sde_native.wrecks` and the native
//! `wreckTypeID` field of `sde_native.types`.
//! Other native wreck fields are not loaded.
use crate::Executor;
use crate::Error;

use infinity_sde::rows::wrecks::{WreckRow, TypeWreckRow};
fn wreck_from_row(row: &tokio_postgres::Row) -> WreckRow {
    WreckRow { group_key: row.get("group_key"), race_key: row.get("race_key"), type_id: row.get("type_id") }
}
pub async fn load(ex: &(impl Executor + ?Sized)) -> Result<Vec<WreckRow>, Error> {
    Ok(ex.query("SELECT w.key AS group_key, r.key AS race_key, r.value AS type_id FROM sde_native.wrecks w LEFT JOIN LATERAL jsonb_each_text(CASE WHEN jsonb_typeof(w.data->'raceIdToWreckTypeId') = 'object' THEN w.data->'raceIdToWreckTypeId' ELSE '{}'::jsonb END) r ON true", &[]).await?.iter().map(wreck_from_row).collect())
}

fn type_wreck_from_row(row: &tokio_postgres::Row) -> TypeWreckRow {
    TypeWreckRow { type_id: row.get("type_id"), wreck_type_id: row.get("wreck_type_id") }
}
/// The native per-type `wreckTypeID` declarations: a plain integer, or a
/// keyed object when the dataset nests it. Rows without the field stay out.
pub async fn type_wrecks(ex: &(impl Executor + ?Sized)) -> Result<Vec<TypeWreckRow>, Error> {
    Ok(ex.query("SELECT key::int AS type_id, COALESCE((data->'wreckTypeID')->>'_key', data->>'wreckTypeID')::int AS wreck_type_id FROM sde_native.types WHERE data ? 'wreckTypeID' ORDER BY key::int", &[]).await?.iter().map(type_wreck_from_row).collect())
}
