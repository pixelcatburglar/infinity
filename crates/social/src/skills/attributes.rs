//! Base character training attributes for characterskills/util.py and cold Fit loading.
//! Uses persisted game.character_respec values or startup SDE bloodlines.
//! Effective implants, boosters and expert-system dogma remain with the real Fit evaluator.
use infinity_service::call::{db_err, CallError};
use infinity_core::consts::dogma::CHAR_ATTRIBUTES;
use infinity_storage::Executor;
use std::collections::HashMap;

/// Server fallback for missing SDE bloodline attributes.
const FALLBACK_BLOODLINE_ATTRIBUTE: i32 = 5;
/// Server character attribute calculation offset.
const CHARACTER_ATTRIBUTE_OFFSET: f64 = 17.0;


/// Persisted remap or bloodline-derived starting values before modifiers.
pub async fn base_character_attributes(db: &(impl Executor + ?Sized), sde: &infinity_sde::Sde, char_id: i64) -> Result<HashMap<i64, f64>, CallError> {
    let bases = infinity_storage::dao::characters::attributes::respec(db, char_id).await.map_err(db_err)?.and_then(|r| r.bases);
    let bloodline = if bases.is_none() {
        Some(infinity_storage::dao::characters::attributes::bloodline(db, char_id).await.map_err(db_err)?)
    } else { None };
    base_character_attributes_from(sde, char_id, bases.as_deref(), bloodline)
}

/// Apply the same starting-attribute rules to already loaded values.
pub fn base_character_attributes_from(sde: &infinity_sde::Sde, char_id: i64, bases: Option<&[i32]>, bloodline: Option<i32>) -> Result<HashMap<i64, f64>, CallError> {
    if let Some(bases) = bases {
        return Ok(CHAR_ATTRIBUTES.iter().zip(bases).map(|(a, value)| (*a, f64::from(*value))).collect());
    }
    let id = bloodline.ok_or_else(|| CallError::Internal(anyhow::anyhow!("missing character {char_id} for base attributes")))?;
    let r = sde.characters.bloodline(id as i64).ok_or_else(|| CallError::Internal(anyhow::anyhow!("missing bloodline {id} for character {char_id}")))?;
    let values = [r.charisma, r.intelligence, r.memory, r.perception, r.willpower];
    Ok(CHAR_ATTRIBUTES.iter().zip(values).map(|(a, value)| (*a, value.unwrap_or(FALLBACK_BLOODLINE_ATTRIBUTE) as f64 + CHARACTER_ATTRIBUTE_OFFSET)).collect())
}
