//! Mining damage-cloud dogma attribute IDs from client dogma/const.py.
//! Effective operands and cloud type data come from SDE and the resident fit.

/// Client dogma/const.py `attributeDamageCloudChance`.
pub const ATTR_DAMAGE_CLOUD_CHANCE: i32 = 522;
/// Client dogma/const.py `attributeDamageCloudType`.
pub const ATTR_DAMAGE_CLOUD_TYPE: i32 = 546;
/// SDE dogmaattributes `damageCloudChanceReduction`.
pub const ATTR_DAMAGE_CLOUD_CHANCE_REDUCTION: i32 = 543;
/// SDE dogmaeffects `damageCloudChanceReductionFixed`.
pub const EFFECT_DAMAGE_CLOUD_CHANCE_REDUCTION_FIXED: i32 = 5372;
/// SDE dogmaeffects `deepCoreMiningSkillBoostDamageCloudChanceReductionMul`.
pub const EFFECT_DEEP_CORE_MINING_CLOUD_REDUCTION: i32 = 5373;
