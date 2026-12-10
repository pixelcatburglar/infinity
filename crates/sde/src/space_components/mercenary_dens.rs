//! Mercenary-den attack-notice admission from real reinforcement components.
//! Mirrors the reinforcement component read by `spacecomponents/common/helper.py`;
//! startup owns the immutable definition, while accepted-hit state and durable
//! notices belong to the runtime. Economic and reinforcement policies are not
//! inferred from these fields.
use anyhow::{ensure, Context};
use serde_json::Value;
use super::{integer, number};

/// Native component percentages use a zero-to-one-hundred scale.
const PERCENT: f64 = 100.0;

#[derive(Clone, Copy, Debug)]
pub struct EmitAttackDefinition {
    /// `reinforce.emitAttack.frequency`, in seconds.
    pub frequency_seconds: i64,
    /// `reinforce.emitAttack.shieldLevelThreshold`, in percent, not a fraction.
    pub shield_percent: f64,
}

pub(super) fn definition(ty: &crate::types::TypeData, data: &Value) -> anyhow::Result<EmitAttackDefinition> {
    ensure!(ty.category_id == Some(infinity_core::consts::CATEGORY_DEPLOYABLE), "mercenary-den component category");
    data.get("mercenaryDen").context("missing mercenaryDen component")?;
    let emit = data.get("reinforce").and_then(|reinforce| reinforce.get("emitAttack")).context("missing mercenary-den reinforce.emitAttack")?;
    let row = EmitAttackDefinition {
        frequency_seconds: integer(emit, "frequency")?,
        shield_percent: number(emit, "shieldLevelThreshold")?,
    };
    ensure!(row.frequency_seconds > 0 && row.frequency_seconds.checked_mul(infinity_core::consts::FILETIME_SECOND).is_some()
        && row.shield_percent.is_finite() && (0.0..=PERCENT).contains(&row.shield_percent), "invalid mercenary-den emitAttack");
    Ok(row)
}
