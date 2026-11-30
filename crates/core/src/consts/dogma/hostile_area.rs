//! Published ship burst-projector admission constants from inventorycommon/const.py
//! and SDE dgmEffects. Fitted operands remain in the loaded dogma dataset.
use super::*;
/// SDE invGroups: ship Burst Projectors (not Standup structure modules).
pub const GROUP_PROJECTOR: i32 = 842;
/// SDE doomsdayAOE effects: bubble, damp, ECM, neut, paint, track, web.
pub const EFFECTS: [i32; 7] = [EFFECT_EXCLUDED_6482, EFFECT_EXCLUDED_6481, EFFECT_EXCLUDED_6513,
    EFFECT_EXCLUDED_6477, EFFECT_EXCLUDED_6478, EFFECT_EXCLUDED_6479, EFFECT_EXCLUDED_6476];
/// Client dogma.const.attributeIsPointTargeted.
pub const ATTR_IS_POINT_TARGETED: i32 = 2269;
