//! Startup repairable-ship FSD configuration and variation projections from
//! `sde_native.repairabletypesconfig`, `sde_native.typerefurbishedcomponentconfig`,
//! `sde_native.unrepairableitemsconfig`, `sde_native.typematerials`, native
//! `sde_native.types` JSON for variation parent and meta fields, and typed
//! `sde.inv_types` for catalog identifiers, groups, categories and publication.
//! Consumers mirror `repairableShip/fsd` and `repairableShip/common/methods.py`;
//! validation belongs to `infinity_sde::repairable_ship`.

use crate::Executor;
use tokio_postgres::Row;
use infinity_sde::rows::repairable_ship::{ConfigRow, VariationRow, RandomizedMaterialRow, CatalogueRow};

/// One whole single-row native configuration document as JSON text.
fn config_row(row: &Row) -> ConfigRow {
    ConfigRow { data: row.get("data") }
}

/// `repairableShip/fsd` RepairableTypesConfigFSDLoader.
pub async fn repairable_types(ex: &(impl Executor + ?Sized)) -> Result<Vec<ConfigRow>, crate::Error> {
    Ok(ex.query("SELECT data::text AS data FROM sde_native.repairabletypesconfig ORDER BY row_no", &[]).await?
        .iter().map(config_row).collect())
}

/// `repairableShip/fsd` TypeRefurbishedComponentConfigFSDLoader.
pub async fn refurbished_components(ex: &(impl Executor + ?Sized)) -> Result<Vec<ConfigRow>, crate::Error> {
    Ok(ex.query("SELECT data::text AS data FROM sde_native.typerefurbishedcomponentconfig ORDER BY row_no", &[]).await?
        .iter().map(config_row).collect())
}

/// `repairableShip/fsd` UnRepairableItemsConfigFSDLoader.
pub async fn unrepairable_items(ex: &(impl Executor + ?Sized)) -> Result<Vec<ConfigRow>, crate::Error> {
    Ok(ex.query("SELECT data::text AS data FROM sde_native.unrepairableitemsconfig ORDER BY row_no", &[]).await?
        .iter().map(config_row).collect())
}

/// Per-type variation facts: `sde.inv_types` supplies catalog identifiers,
/// groups, categories and publication; `sde_native.types` JSON supplies parent
/// and meta fields. A parent is projected only for published types, mirroring
/// `evetypes.GetVariationParentTypeIDOrNone` reachability.
fn variation_row(row: &Row) -> VariationRow {
    VariationRow {
        type_id: row.get("type_id"),
        group_id: row.get("group_id"),
        category_id: row.get("category_id"),
        parent: row.get("parent"),
        meta_level: row.get("meta_level"),
    }
}
pub async fn variations(ex: &(impl Executor + ?Sized)) -> Result<Vec<VariationRow>, crate::Error> {
    Ok(ex.query(
        "SELECT t.type_id AS type_id, t.group_id AS group_id, t.category_id AS category_id, \
         CASE WHEN t.published THEN (n.data->>'variationParentTypeID')::integer END AS parent, \
         (n.data->>'metaLevel')::double precision AS meta_level \
         FROM sde.inv_types t LEFT JOIN sde_native.types n ON n.key::integer = t.type_id \
         ORDER BY t.type_id",
        &[],
    ).await?.iter().map(variation_row).collect())
}

/// Types whose `typeMaterials.randomizedMaterials` list is non-empty; presence
/// only, the randomized drops themselves are not projected.
fn randomized_material_row(row: &Row) -> RandomizedMaterialRow {
    RandomizedMaterialRow { type_id: row.get("type_id") }
}
pub async fn randomized_materials(ex: &(impl Executor + ?Sized)) -> Result<Vec<RandomizedMaterialRow>, crate::Error> {
    Ok(ex.query(
        "SELECT key::integer AS type_id FROM sde_native.typematerials \
         WHERE jsonb_typeof(data->'randomizedMaterials') = 'array' \
         AND jsonb_array_length(data->'randomizedMaterials') > 0 ORDER BY key::integer",
        &[],
    ).await?.iter().map(randomized_material_row).collect())
}

/// Every known group or category ID for unrepairable-reference validation.
fn catalogue_row(row: &Row) -> CatalogueRow {
    CatalogueRow { group_id: row.get("group_id"), category_id: row.get("category_id") }
}
pub async fn catalogue(ex: &(impl Executor + ?Sized)) -> Result<Vec<CatalogueRow>, crate::Error> {
    Ok(ex.query(
        "SELECT group_id, NULL::integer AS category_id FROM sde.inv_groups \
         UNION ALL SELECT NULL::integer, category_id FROM sde.inv_categories",
        &[],
    ).await?.iter().map(catalogue_row).collect())
}
