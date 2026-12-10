//! Startup inventory and dogma association projections from typed `sde` tables.
//! Native types supply `isisGroupID` for `evetypes.GetShipGroupID`; dogma consumers include
//! `eve/common/script/dogma/baseDogmaLocation.py:1960-1967`.
//! Only consumed columns are projected, not whole native documents.
use crate::Executor;
use tokio_postgres::Row;

use infinity_sde::rows::types::{TypeRow, GroupRow, CategoryRow, AttributeRow, EffectRow, MaterialRow};

fn type_from_row(row: &Row) -> TypeRow {
        TypeRow {
            type_id: row.get("type_id"),
            group_id: row.get("group_id"),
            category_id: row.get("category_id"),
            ship_class: row.get("ship_class"),
            name: row.get("name"),
            lower_name: row.get("lower_name"),
            mass: row.get("mass"),
            capacity: row.get("capacity"),
            volume: row.get("volume"),
            radius: row.get("radius"),
            portion_size: row.get("portion_size"),
            base_price: row.get("base_price"),
            meta_level: row.get("meta_level"),
            published: row.get("published"),
            market_group_id: row.get("market_group_id"),
            race_id: row.get("race_id"),
            icon_id: row.get("icon_id"),
        }
}
pub async fn types(ex: &(impl Executor + ?Sized)) -> Result<Vec<TypeRow>, crate::Error> {
    Ok(ex.query("SELECT t.type_id, t.group_id, t.category_id, (n.data->>'isisGroupID')::integer AS ship_class, t.name, lower(t.name) AS lower_name, t.mass::float8 AS mass, t.capacity::float8 AS capacity, t.volume::float8 AS volume, t.radius::float8 AS radius, t.portion_size, t.base_price::float8 AS base_price, (n.data->>'metaLevel')::bigint AS meta_level, t.published, t.market_group_id, t.race_id, t.icon_id FROM sde.inv_types t LEFT JOIN sde_native.types n ON n.key = t.type_id::text ORDER BY t.type_id", &[]).await?.iter().map(type_from_row).collect())
}
fn group_from_row(row: &Row) -> GroupRow {
        GroupRow {
            group_id: row.get("group_id"),
            category_id: row.get("category_id"),
            name: row.get("name"),
            lower_name: row.get("lower_name"),
        }
}
pub async fn groups(ex: &(impl Executor + ?Sized)) -> Result<Vec<GroupRow>, crate::Error> {
    Ok(ex.query("SELECT group_id, category_id, name, lower(name) AS lower_name FROM sde.inv_groups ORDER BY group_id", &[]).await?.iter().map(group_from_row).collect())
}
fn category_from_row(row: &Row) -> CategoryRow {
        CategoryRow {
            category_id: row.get("category_id"),
            name: row.get("name"),
        }
}
pub async fn categories(ex: &(impl Executor + ?Sized)) -> Result<Vec<CategoryRow>, crate::Error> {
    Ok(ex.query("SELECT category_id, name FROM sde.inv_categories ORDER BY category_id", &[]).await?.iter().map(category_from_row).collect())
}
fn attribute_from_row(row: &Row) -> AttributeRow {
        AttributeRow {
            type_id: row.get("type_id"),
            attribute_id: row.get("attribute_id"),
            value: row.get("value"),
        }
}
pub async fn attributes(ex: &(impl Executor + ?Sized)) -> Result<Vec<AttributeRow>, crate::Error> {
    Ok(ex.query("SELECT type_id, attribute_id, value::float8 AS value FROM sde.type_attributes ORDER BY type_id, attribute_id", &[]).await?.iter().map(attribute_from_row).collect())
}
fn effect_from_row(row: &Row) -> EffectRow {
        EffectRow {
            type_id: row.get("type_id"),
            effect_id: row.get("effect_id"),
            is_default: row.get("is_default"),
        }
}
pub async fn effects(ex: &(impl Executor + ?Sized)) -> Result<Vec<EffectRow>, crate::Error> {
    Ok(ex.query("SELECT type_id, effect_id, is_default FROM sde.type_effects ORDER BY type_id, effect_id", &[]).await?.iter().map(effect_from_row).collect())
}
fn material_from_row(row: &Row) -> MaterialRow {
        MaterialRow {
            type_id: row.get("type_id"),
            material_type_id: row.get("material_type_id"),
            quantity: row.get("quantity"),
        }
}
pub async fn materials(ex: &(impl Executor + ?Sized)) -> Result<Vec<MaterialRow>, crate::Error> {
    Ok(ex.query("SELECT type_id, material_type_id, quantity FROM sde.inv_type_materials ORDER BY type_id, material_type_id", &[]).await?.iter().map(material_from_row).collect())
}
