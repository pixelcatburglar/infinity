//! Fighter ability operand descriptors from `fighters/abilityAttributes.py`
//! and `dogma/const.py`. These are attribute identities, not gameplay values;
//! effective values always come from the resident fit. Carrier families only.

use infinity_core::consts::dogma::*;

#[derive(Clone, Copy)]
pub struct Profile {
    pub duration: i32,
    pub optimal: Option<i32>,
    pub falloff: Option<i32>,
    pub resistance: Option<i32>,
}

/// Source dogma pointers use zero for unset. Dynamic effective operands obey
/// the same finite/integral rule as their startup content validation.
pub fn pointer(value: f64) -> Result<Option<i32>, ()> {
    if !value.is_finite() || value.fract() != 0.0 || value < 0.0 || value > f64::from(i32::MAX) { return Err(()); }
    Ok((value > 0.0).then_some(value as i32))
}

pub fn profile(effect: i32) -> Option<Profile> {
    let (duration, optimal, falloff, resistance) = match effect {
        EFFECT_EXCLUDED_6465 => (2233, Some(2236), Some(2237), None),
        EFFECT_EXCLUDED_6431 => (2182, Some(2149), None, Some(2170)),
        EFFECT_EXCLUDED_6440 => (2158, None, None, None),
        EFFECT_EXCLUDED_6441 => (2157, None, None, None),
        EFFECT_EXCLUDED_6439 => (2123, None, None, None),
        EFFECT_EXCLUDED_6442 => (2155, None, None, None),
        EFFECT_EXCLUDED_6435 => (2183, Some(2186), Some(2187), Some(2188)),
        EFFECT_EXCLUDED_6436 => (2203, Some(2204), None, None),
        EFFECT_EXCLUDED_6464 => (2238, Some(2239), None, None),
        EFFECT_EXCLUDED_6437 => (2220, Some(2221), Some(2222), Some(2252)),
        EFFECT_EXCLUDED_6434 => (2208, Some(2209), Some(2210), Some(2207)),
        // Bomb and kamikaze carry their duration on the actual effect row.
        EFFECT_EXCLUDED_6485 | EFFECT_EXCLUDED_6554 => return None,
        _ => return None,
    };
    Some(Profile { duration, optimal, falloff, resistance })
}

/// Client fighter missile operands, in EM/thermal/kinetic/explosive order.
pub const ATTACK_DAMAGE: [i32; 4] = [2227, 2228, 2229, 2230];
pub const SALVO_DAMAGE: [i32; 4] = [2131, 2132, 2133, 2134];
/// Client fighter missile multiplier, cloud, velocity, factor and sensitivity.
pub const ATTACK_APPLICATION: [i32; 5] = [2226, 2234, 2235, 2231, 2232];
pub const SALVO_APPLICATION: [i32; 5] = [2130, 2125, 2126, 2127, 2128];
/// Client racial strengths in the shared primary-sensor order.
pub const ECM_STRENGTH: [i32; 4] = [2246, 2247, 2248, 2249];
/// Client fighter capacitor neutralization amount.
pub const NEUT_AMOUNT: i32 = 2211;
/// Client fighter launch-bomb type pointer.
pub const BOMB_TYPE: i32 = 2324;
/// Client fighter micro jump distance and signature bloom.
pub const MICROJUMP_DISTANCE: i32 = 2154;
pub const MICROJUMP_BLOOM: i32 = 2156;
/// Client KamikazeAttack uses ordinary thermalDamage, not dedicated thermal.
pub const KAMIKAZE_DAMAGE: [i32; 4] = [2325, ATTR_THERMAL_DAMAGE, 2327, 2328];
pub const KAMIKAZE_CLOUD: i32 = 2329;
pub const KAMIKAZE_RANGE: i32 = 2330;

/// Supplement native fighter effects at the same startup boundary as the
/// ordinary Python effects. A fighter projection's receiver is its own ball,
/// not the controlling hull represented by `Key::Ship` in an owned-craft fit.
pub(super) fn supplement(effect: &mut super::Effect) {
    use super::Modifier;
    const POST_PERCENT: i32 = 6;
    const MOD_ADD: i32 = 2;
    const POST_MUL: i32 = 4;
    // Client dogma fighter propulsion, tackle and evasive-maneuver operands.
    const AB_SPEED: i32 = 2151;
    const MWD_SPEED: i32 = 2152;
    const MWD_SIGNATURE: i32 = 2153;
    const EVASION_SPEED: i32 = 2224;
    const EVASION_SIGNATURE: i32 = 2225;
    const EVASION_RESONANCES: [i32; 4] = [2118, 2119, 2120, 2121];
    const WEB_SPEED: i32 = 2184;
    const DISRUPT_POINTS: i32 = 2205;
    const TACKLE_SPEED: i32 = 2242;
    const TACKLE_POINTS: i32 = 2425;
    let rows: &[(i32, i32, i32)] = match effect.effect_id {
        EFFECT_EXCLUDED_6440 => &[(ATTR_MAX_VELOCITY, AB_SPEED, POST_PERCENT)],
        EFFECT_EXCLUDED_6441 => &[
            (ATTR_MAX_VELOCITY, MWD_SPEED, POST_PERCENT),
            (ATTR_SIGNATURE_RADIUS, MWD_SIGNATURE, POST_PERCENT),
        ],
        EFFECT_EXCLUDED_6439 => &[
            (ATTR_MAX_VELOCITY, EVASION_SPEED, POST_PERCENT),
            (ATTR_SIGNATURE_RADIUS, EVASION_SIGNATURE, POST_PERCENT),
            (ATTR_SHIELD_EM_DAMAGE_RESONANCE, EVASION_RESONANCES[0], POST_MUL),
            (ATTR_SHIELD_THERMAL_DAMAGE_RESONANCE, EVASION_RESONANCES[1], POST_MUL),
            (ATTR_SHIELD_KINETIC_DAMAGE_RESONANCE, EVASION_RESONANCES[2], POST_MUL),
            (ATTR_SHIELD_EXPLOSIVE_DAMAGE_RESONANCE, EVASION_RESONANCES[3], POST_MUL),
        ],
        EFFECT_EXCLUDED_6442 => &[(ATTR_SIGNATURE_RADIUS, MICROJUMP_BLOOM, POST_PERCENT)],
        EFFECT_EXCLUDED_6435 => &[(ATTR_MAX_VELOCITY, WEB_SPEED, POST_PERCENT)],
        EFFECT_EXCLUDED_6436 => &[(ATTR_WARP_SCRAMBLE_STATUS, DISRUPT_POINTS, MOD_ADD)],
        EFFECT_EXCLUDED_6464 => &[
            (ATTR_MAX_VELOCITY, TACKLE_SPEED, POST_PERCENT),
            (ATTR_WARP_SCRAMBLE_STATUS, TACKLE_POINTS, MOD_ADD),
        ],
        _ => return,
    };
    if effect.modifiers.is_empty() {
        effect.modifiers.extend(rows.iter().map(|&(modified, modifying, op)| Modifier {
            func: "ItemModifier".into(), domain: "targetID".into(), op, modified, modifying,
            group: None, skill: None, target_category: None,
        }));
    } else if matches!(effect.effect_id, EFFECT_EXCLUDED_6440 | EFFECT_EXCLUDED_6441 | EFFECT_EXCLUDED_6439 | EFFECT_EXCLUDED_6442) {
        for modifier in &mut effect.modifiers {
            if modifier.func == "ItemModifier" && matches!(modifier.domain.as_str(), "shipID" | "itemID") {
                modifier.domain = "targetID".into();
            }
        }
    }
}
