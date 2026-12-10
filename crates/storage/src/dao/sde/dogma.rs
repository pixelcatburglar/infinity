//! Startup dogma metadata and ordered modifier projections from typed `sde` tables.
//! This DAO has no direct client mirror; fitting consumers include
//! `dogma/effects/modifiers.py:8-140` and `dogma/const.py:7-51`.
//! Full modifier JSON and unsupported effect fields are not retained.
use crate::Executor;
use tokio_postgres::Row;

use infinity_sde::rows::dogma::{AttributeRow, EffectRow, ModifierRow};

fn attribute_from_row(row: &Row) -> AttributeRow {
        AttributeRow {
            attribute_id: row.get("attribute_id"),
            name: row.get("name"),
            default_value: row.get("default_value"),
            stackable: row.get("stackable"),
            high_is_good: row.get("high_is_good"),
        }
}
pub async fn attributes(ex: &(impl Executor + ?Sized)) -> Result<Vec<AttributeRow>, crate::Error> {
    Ok(ex.query("SELECT attribute_id, name, default_value::float8 AS default_value, stackable, high_is_good FROM sde.dogma_attributes ORDER BY attribute_id", &[]).await?.iter().map(attribute_from_row).collect())
}
fn effect_from_row(row: &Row) -> EffectRow {
        EffectRow {
            effect_id: row.get("effect_id"),
            name: row.get("name"),
            guid: row.get("guid"),
            effect_category: row.get("effect_category"),
            duration_attribute_id: row.get("duration_attribute_id"),
            fitting_usage_chance_attribute_id: row.get("fitting_usage_chance_attribute_id"),
            is_offensive: row.get("is_offensive"), is_assistance: row.get("is_assistance"),
            disallow_auto_repeat: row.get("disallow_auto_repeat"), electronic_chance: row.get("electronic_chance"),
            propulsion_chance: row.get("propulsion_chance"), discharge_attribute_id: row.get("discharge_attribute_id"),
            range_attribute_id: row.get("range_attribute_id"), falloff_attribute_id: row.get("falloff_attribute_id"),
            tracking_attribute_id: row.get("tracking_attribute_id"),
            resistance_attribute_id: row.get("resistance_attribute_id"),
        }
}
pub async fn effects(ex: &(impl Executor + ?Sized)) -> Result<Vec<EffectRow>, crate::Error> {
    Ok(ex.query("SELECT effect_id, name, guid, effect_category, duration_attribute_id, fitting_usage_chance_attribute_id, COALESCE(is_offensive, false) AS is_offensive, COALESCE(is_assistance, false) AS is_assistance, COALESCE(disallow_auto_repeat, false) AS disallow_auto_repeat, COALESCE(electronic_chance, false) AS electronic_chance, COALESCE(propulsion_chance, false) AS propulsion_chance, discharge_attribute_id, range_attribute_id, falloff_attribute_id, tracking_speed_attribute_id AS tracking_attribute_id, resistance_attribute_id FROM sde.dogma_effects ORDER BY effect_id", &[]).await?.iter().map(effect_from_row).collect())
}
/// Server sentinel for an absent modifier operation, outside supported operations.
const MISSING_MODIFIER_OPERATION: i32 = -100;
fn modifier_from_row(row: &Row) -> ModifierRow {
        ModifierRow { effect_id: row.get("effect_id"), func: row.get("func"),
            domain: row.get("domain"), op: row.get("op"),
            modified: row.get("modified"), modifying: row.get("modifying"),
            group: row.get("group"), skill: row.get("skill") }
}
pub async fn modifiers(ex: &(impl Executor + ?Sized)) -> Result<Vec<ModifierRow>, crate::Error> {
    Ok(ex.query("SELECT e.effect_id, COALESCE(m.value->>'func', '') AS func, COALESCE(m.value->>'domain', '') AS domain, COALESCE((m.value->>'operation')::int, $1) AS op, COALESCE((m.value->>'modifiedAttributeID')::int, 0) AS modified, COALESCE((m.value->>'modifyingAttributeID')::int, 0) AS modifying, (m.value->>'groupID')::int AS \"group\", (m.value->>'skillTypeID')::int AS skill FROM sde.dogma_effects e CROSS JOIN LATERAL jsonb_array_elements(CASE WHEN jsonb_typeof(e.modifier_info) = 'array' THEN e.modifier_info ELSE '[]'::jsonb END) WITH ORDINALITY AS m(value, ordinal) ORDER BY e.effect_id, m.ordinal", &[&MISSING_MODIFIER_OPERATION]).await?.iter().map(modifier_from_row).collect())
}
