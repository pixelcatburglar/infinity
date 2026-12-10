//! SDE effect IDs for non-stationary auxiliary module activations.
//! Timing and movement restrictions are read from dogma, not fixed here.

/// SDE dgmEffects: warpCoreStabilizerActive.
pub const EFFECT_WARP_CORE_STABILIZER: i32 = 8121;
/// SDE dgmEffects: moduleBonusNetworkedSensorArray.
pub const EFFECT_NETWORKED_SENSOR_ARRAY: i32 = 6567;
/// SDE dgmEffects: moduleBonusIntegratedSensorArray.
pub const EFFECT_INTEGRATED_SENSOR_ARRAY: i32 = 12597;
/// SDE dgmEffects: massEntanglerEffect5.
pub const EFFECT_ZERO_POINT_MASS_ENTANGLER: i32 = 7142;
/// SDE dgmEffects: moduleBonusPowerSystemPolarizationModule.
pub const EFFECT_POWER_SYSTEM_POLARIZATION: i32 = 11502;
/// Client dogma/const.py `attributeSignatureRadiusBonusPercent`.
pub const ATTR_SIGNATURE_RADIUS_BONUS_PERCENT: i32 = 973;
