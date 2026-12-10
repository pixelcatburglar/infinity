//! Numeric behavior dispatch and modifier fallback for SDE dogma effects.
//! Client counterparts are named in `dogma/const.py` and `dogma/pythonEffects`.
//! Out-of-scope effects are rejected even if they contain modifier rows;
//! classifying a later-wave kind does not implement its lifecycle behavior.
//! Sensor arrays, the zero-point mass entangler and power-system polarization
//! use the modifier fallback: their SDE modifiers own warp restrictions, and
//! effective attribute 906 owns cloak/hull-exit commitment. They do not borrow
//! stationary ship-mode stopping or acquire a cooldown absent attribute 669.
use infinity_core::{consts::{*, dogma::*}};
use infinity_core::consts::dogma::disruptive_lance::EFFECT_DEBUFF_LANCE;
use infinity_sde::Sde;
use super::{command_burst::CommandBurstFamily, EffectKind, JammingType};

use super::festival::GROUP_MISSILE_LAUNCHER_FESTIVAL;
/// Client inventorycommon/const.py: groupBubbleProbeLauncher.
pub(super) const GROUP_BUBBLE_PROBE_LAUNCHER: i64 = 589;
/// Client inventorycommon/const.py: groupMissileLauncherBomb.
const GROUP_BOMB_LAUNCHER: i64 = 862;

/// Player activations are module effects. Combat launchers, including XL
/// torpedoes, XL cruise missiles and rapid torpedoes, share the missile lifecycle.
/// Festival launchers require their published ordinary-launcher predicate;
/// bubble probes and bombs use their separate lifecycles. Heat and deactivation
/// use the same predicate without requiring a loaded charge.
pub(super) fn activation_in_scope(sde: &Sde, type_id: i32, kind: EffectKind) -> bool {
    let Some(row) = sde.types.get(type_id) else { return false };
    let (category, group) = (i64::from(row.category_id.unwrap_or(0)), i64::from(row.group_id.unwrap_or(0)));
    category == i64::from(CATEGORY_MODULE)
        && if kind == EffectKind::Missile && group == GROUP_MISSILE_LAUNCHER_FESTIVAL {
            super::festival::launcher_in_scope(sde, type_id)
        } else {
            !(kind == EffectKind::Missile && matches!(group,
                GROUP_MISSILE_LAUNCHER_FESTIVAL | GROUP_BUBBLE_PROBE_LAUNCHER |
                GROUP_BOMB_LAUNCHER))
        }
}

/// SDE dogma effect attribute-ID columns, in descriptor array order.
#[derive(Clone, Copy)]
pub(crate) enum EffectAttribute { Duration, Discharge, Range, Falloff, Tracking, Resistance }

/// SDE dogma effect boolean columns, in descriptor bit order.
#[derive(Clone, Copy)]
pub(crate) enum EffectFlag { Offensive, Assistance, DisallowAutoRepeat, ElectronicChance, PropulsionChance }

/// Client dogma/const.py: dgmEffActivation, dgmEffTarget, dgmEffOnline.
const ACTIVE_CATEGORIES: [i32; 3] = [1, 2, 4];

/// Resolved behavior and SDE metadata needed by effect consumers.
#[derive(Clone)]
pub(crate) struct Effect {
    pub(crate) id: i64,
    pub(crate) kind: EffectKind,
    pub(crate) guid: Option<String>,
    category: Option<i32>,
    attributes: [Option<i32>; 6],
    flags: u8,
    /// Accepted ordinary festival admission. Absent for every other effect,
    /// including a festival module that has not been admitted this activation.
    pub(super) festival: Option<super::festival::Admission>,
}

impl Effect {
    fn from_row(row: &infinity_sde::dogma::Effect, kind: EffectKind) -> Self {
        let mut attributes = [None; 6];
        for (key, value) in [
            (EffectAttribute::Duration, row.duration_attribute_id),
            (EffectAttribute::Discharge, row.discharge_attribute_id),
            (EffectAttribute::Range, row.range_attribute_id),
            (EffectAttribute::Falloff, row.falloff_attribute_id),
            (EffectAttribute::Tracking, row.tracking_attribute_id),
            (EffectAttribute::Resistance, row.resistance_attribute_id),
        ] { attributes[key as usize] = value; }
        let mut flags = 0;
        for (key, value) in [
            (EffectFlag::Offensive, row.is_offensive),
            (EffectFlag::Assistance, row.is_assistance),
            (EffectFlag::DisallowAutoRepeat, row.disallow_auto_repeat),
            (EffectFlag::ElectronicChance, row.electronic_chance),
            (EffectFlag::PropulsionChance, row.propulsion_chance),
        ] { if value { flags |= 1 << key as u8; } }
        Self {
            id: i64::from(row.effect_id), kind,
            guid: row.guid.clone().filter(|g| !g.is_empty()),
            category: row.effect_category, attributes, flags, festival: None,
        }
    }

    pub(crate) fn attribute(&self, key: EffectAttribute) -> Option<i32> { self.attributes[key as usize] }
    pub(crate) fn has(&self, key: EffectFlag) -> bool { self.flags & (1 << key as u8) != 0 }
    pub(super) fn set_flag(&mut self, key: EffectFlag, value: bool) {
        if value { self.flags |= 1 << key as u8; } else { self.flags &= !(1 << key as u8); }
    }
    pub(super) fn manually_activatable(&self) -> bool {
        // The clone vat bay accepts clone jumps only while its activation is
        // accepted, so it is always manually activatable regardless of the
        // category row other passive modifier effects carry.
        self.id == i64::from(EFFECT_CLONE_JUMP_ACCEPTING)
            || self.kind != EffectKind::Modifiers
            || self.category.is_some_and(|category| ACTIVE_CATEGORIES.contains(&category))
    }
}

pub(crate) fn resolve(sde: &Sde, effect_id: i32) -> Option<Effect> {
    let row = sde.dogma.effect(effect_id)?;
    Some(Effect::from_row(row, classify(effect_id, !row.modifiers().is_empty())?))
}

/// Source-specific fighter admission never makes a fighter effect a valid
/// ordinary module activation. Callers must hold a live fighter-slot fence.
pub(in crate::services) fn fighter(sde: &Sde, effect_id: i32) -> Option<Effect> {
    let kind = match effect_id {
        EFFECT_EXCLUDED_6435 => EffectKind::Projected { jamming: JammingType::Webify },
        EFFECT_EXCLUDED_6436 => EffectKind::Projected { jamming: JammingType::Disrupt },
        EFFECT_EXCLUDED_6464 => EffectKind::Projected { jamming: JammingType::Scramble },
        EFFECT_EXCLUDED_6437 => EffectKind::Ecm,
        EFFECT_EXCLUDED_6434 => EffectKind::Neutralizer,
        EFFECT_EXCLUDED_6440 | EFFECT_EXCLUDED_6441 | EFFECT_EXCLUDED_6439 | EFFECT_EXCLUDED_6442 => EffectKind::Modifiers,
        _ => return None,
    };
    Some(Effect::from_row(sde.dogma.effect(effect_id)?, kind))
}



pub(crate) fn kind(sde: &Sde, effect_id: i32) -> Option<EffectKind> {
    classify(effect_id, sde.dogma.effect(effect_id).is_some_and(|effect| !effect.modifiers().is_empty()))
}

pub(super) fn classify(effect_id: i32, has_modifiers: bool) -> Option<EffectKind> {
    use EffectKind::*;
    Some(match effect_id {
        EFFECT_TARGET_ATTACK => Turret,
        EFFECT_PROJECTILE_FIRED => Turret,
        EFFECT_TARGET_DISINTEGRATOR_ATTACK => Turret,
        EFFECT_USE_MISSILES => Missile,
        EFFECT_SHIELD_BOOSTING => LocalRepair { layer: 0, amount_attr: ATTR_SHIELD_BONUS },
        EFFECT_ARMOR_REPAIR => LocalRepair { layer: 1, amount_attr: ATTR_ARMOR_DAMAGE_AMOUNT },
        EFFECT_STRUCTURE_REPAIR => LocalRepair { layer: 2, amount_attr: ATTR_STRUCTURE_DAMAGE_AMOUNT },
        EFFECT_MINING_LASER => Mining,
        EFFECT_MINING_CLOUDS => Mining,
        EFFECT_MINING => Mining,
        EFFECT_HACKING => Hacking,
        EFFECT_PROBE_LAUNCHING if has_modifiers => Modifiers,
        EFFECT_EMP_WAVE => Smartbomb,
        EFFECT_CHAIN_LIGHTNING | EFFECT_ENTITY_CHAIN_LIGHTNING => Vorton,
        EFFECT_FUELED_ARMOR_REPAIR => FueledLocalRepair { layer: 1, amount_attr: ATTR_ARMOR_DAMAGE_AMOUNT, charge_bonus_attr: Some(ATTR_CHARGED_ARMOR_DAMAGE_MULTIPLIER) },
        EFFECT_FUELED_SHIELD_BOOSTING => FueledLocalRepair { layer: 0, amount_attr: ATTR_SHIELD_BONUS, charge_bonus_attr: None },
        EFFECT_POWER_BOOSTER => CapBooster,
        EFFECT_ENERGY_NEUTRALIZER_FALLOFF => Neutralizer,
        EFFECT_ENTITY_ENERGY_NEUTRALIZER_FALLOFF => Neutralizer,
        EFFECT_ENERGY_NOSFERATU_FALLOFF => Nosferatu,
        EFFECT_REMOTE_CAPACITOR_TRANSMITTER => CapTransfer,
        EFFECT_REMOTE_ARMOR_REPAIRER => RemoteRepair { layer: 1 },
        EFFECT_REMOTE_HULL_REPAIRER => RemoteRepair { layer: 2 },
        EFFECT_REMOTE_SHIELD_BOOSTER => RemoteRepair { layer: 0 },
        EFFECT_NPC_REMOTE_ARMOR_REPAIRER => RemoteRepair { layer: 1 },
        EFFECT_NPC_REMOTE_HULL_REPAIRER => RemoteRepair { layer: 2 },
        EFFECT_NPC_REMOTE_SHIELD_BOOSTER => RemoteRepair { layer: 0 },
        EFFECT_ANCILLARY_REMOTE_ARMOR_REPAIRER => RemoteRepair { layer: 1 },
        EFFECT_ANCILLARY_REMOTE_SHIELD_BOOSTER => RemoteRepair { layer: 0 },
        EFFECT_MUTADAPTIVE_REMOTE_ARMOR_REPAIRER => RemoteRepair { layer: 1 },
        EFFECT_REMOTE_ECM_FALLOFF => Ecm,
        EFFECT_ENTITY_ECM_FALLOFF => Ecm,
        EFFECT_ECM_BURST_JAMMER => BurstJammer,
        EFFECT_CLOAKING => Cloak,
        EFFECT_CLOAKING_PROTOTYPE => Cloak,
        EFFECT_CLOAKING_WARP_SAFE => Cloak,
        EFFECT_MICRO_JUMP_DRIVE => MicroJumpDrive,
        EFFECT_SALVAGING => Salvage,
        EFFECT_SALVAGE_DRONE => Salvage,
        EFFECT_TRACTOR_BEAM => Tractor,
        EFFECT_CARGO_SCAN => CargoScan,
        EFFECT_SHIP_SCAN => ShipScan,
        EFFECT_SURVEY_SCAN => SurveyScan,
        EFFECT_TARGET_HOSTILES => AutoTarget,
        EFFECT_TARGET_PASSIVELY => PassiveTarget,
        EFFECT_BOMB_LAUNCHING => Bomb,
        EFFECT_REMOTE_WEBIFIER_FALLOFF => Projected { jamming: JammingType::Webify },
        EFFECT_REMOTE_WEBIFIER_ENTITY => Projected { jamming: JammingType::Webify },
        EFFECT_WARP_DISRUPT => Projected { jamming: JammingType::Disrupt },
        EFFECT_WARP_SCRAMBLE => Projected { jamming: JammingType::Scramble },
        EFFECT_REMOTE_TARGET_PAINT_FALLOFF => Projected { jamming: JammingType::Paint },
        EFFECT_REMOTE_TARGET_PAINT_ENTITY => Projected { jamming: JammingType::Paint },
        EFFECT_REMOTE_SENSOR_DAMP_FALLOFF => Projected { jamming: JammingType::Damp },
        EFFECT_REMOTE_SENSOR_DAMP_ENTITY => Projected { jamming: JammingType::Damp },
        EFFECT_TRACKING_DISRUPTOR => Projected { jamming: JammingType::TrackingDisrupt },
        EFFECT_NPC_WEAPON_DISRUPTOR => Projected { jamming: JammingType::TrackingDisrupt },
        EFFECT_GUIDANCE_DISRUPTOR => Projected { jamming: JammingType::GuidanceDisrupt },
        EFFECT_REMOTE_SENSOR_BOOST => Projected { jamming: JammingType::SensorBoost },
        EFFECT_REMOTE_TRACKING_COMPUTER => Projected { jamming: JammingType::TrackingBoost },
        EFFECT_ANCHOR_DROP => return None,
        EFFECT_ANCHOR_LIFT => return None,
        EFFECT_DEBUFF_LANCE => SuperWeapon,
        EFFECT_EXCLUDED_6482 | EFFECT_EXCLUDED_6481 | EFFECT_EXCLUDED_6513 |
        EFFECT_EXCLUDED_6477 | EFFECT_EXCLUDED_6478 | EFFECT_EXCLUDED_6479 |
        EFFECT_EXCLUDED_6476 => SuperWeapon,
        EFFECT_DOOMSDAY_BEAM_DOT => SuperWeapon,
        EFFECT_DOOMSDAY_CONE_DOT => SuperWeapon,
        EFFECT_EXCLUDED_6474 => return None,
        EFFECT_DOOMSDAY_SLASH => SuperWeapon,
        EFFECT_EXCLUDED_6440 => return None,
        EFFECT_EXCLUDED_6439 => return None,
        EFFECT_EXCLUDED_6485 => return None,
        EFFECT_EXCLUDED_6442 => return None,
        EFFECT_EXCLUDED_6441 => return None,
        EFFECT_INDUSTRIAL_INVULNERABILITY => Modifiers,
        EFFECT_EXCLUDED_6465 => return None,
        EFFECT_EXCLUDED_6437 => return None,
        EFFECT_EXCLUDED_6434 => return None,
        EFFECT_EXCLUDED_6554 => return None,
        EFFECT_EXCLUDED_6431 => return None,
        EFFECT_EXCLUDED_6435 => return None,
        EFFECT_EXCLUDED_6464 => return None,
        EFFECT_EXCLUDED_6436 => return None,
        EFFECT_SUPER_WEAPON_AMARR => SuperWeapon,
        EFFECT_SUPER_WEAPON_CALDARI => SuperWeapon,
        EFFECT_SUPER_WEAPON_GALLENTE => SuperWeapon,
        EFFECT_SUPER_WEAPON_MINMATAR => SuperWeapon,
        EFFECT_NPC_BEHAVIOR_REMOTE_ARMOR => RemoteRepair { layer: 1 },
        EFFECT_NPC_BEHAVIOR_REMOTE_SHIELD => RemoteRepair { layer: 0 },
        EFFECT_NPC_BEHAVIOR_REMOTE_CAPACITOR => CapTransfer,
        EFFECT_NPC_BEHAVIOR_NEUTRALIZER => Neutralizer,
        EFFECT_NPC_BEHAVIOR_NOSFERATU => Nosferatu,
        EFFECT_NPC_BEHAVIOR_ECM => Ecm,
        EFFECT_NPC_BEHAVIOR_MWD => Propulsion,
        EFFECT_NPC_BEHAVIOR_MINING => Mining,
        EFFECT_NPC_BEHAVIOR_SMARTBOMB => Smartbomb,
        EFFECT_NPC_BEHAVIOR_ARMOR_REPAIR => LocalRepair { layer: 1, amount_attr: ATTR_BEHAVIOR_ARMOR_REPAIRER_AMOUNT },
        EFFECT_NPC_BEHAVIOR_SHIELD_BOOST => LocalRepair { layer: 0, amount_attr: ATTR_BEHAVIOR_SHIELD_BOOSTER_AMOUNT },
        EFFECT_NPC_BEHAVIOR_WEB => Projected { jamming: JammingType::Webify },
        EFFECT_NPC_BEHAVIOR_GUIDANCE_DISRUPTOR => Projected { jamming: JammingType::GuidanceDisrupt },
        EFFECT_NPC_BEHAVIOR_TRACKING_DISRUPTOR => Projected { jamming: JammingType::TrackingDisrupt },
        EFFECT_NPC_ENTITY_TRACKING_DISRUPTOR => Projected { jamming: JammingType::TrackingDisrupt },
        EFFECT_NPC_BEHAVIOR_WARP_DISRUPT => Projected { jamming: JammingType::Disrupt },
        EFFECT_NPC_BEHAVIOR_WARP_SCRAMBLE => Projected { jamming: JammingType::Scramble },
        EFFECT_NPC_BEHAVIOR_PAINTER => Projected { jamming: JammingType::Paint },
        EFFECT_NPC_BEHAVIOR_DAMP => Projected { jamming: JammingType::Damp },
        EFFECT_NPC_WARP_SCRAMBLE => Projected { jamming: JammingType::Scramble },
        EFFECT_NPC_WARP_SCRAMBLE_MWD => Projected { jamming: JammingType::Scramble },
        EFFECT_FOCUSED_WARP_SCRAMBLING_SCRIPT => Projected { jamming: JammingType::Scramble },
        EFFECT_FOCUSED_WARP_DISRUPTION_SCRIPT => Projected { jamming: JammingType::Disrupt },
        EFFECT_WARP_DISRUPT_SPHERE => Interdiction,
        EFFECT_ENTOSIS_LINK => Entosis,
        EFFECT_SNOWBALL_LAUNCHING => return None,
        EFFECT_INDUSTRIAL_ITEM_COMPRESSION => Compression,
        // A tactical recloner's accepted activation publishes the actor
        // facility; the arrival protection policy is separate.
        EFFECT_CLONE_RESPAWN_BAY => Modifiers,
        EFFECT_MICRO_JUMP_PORTAL | EFFECT_MICRO_JUMP_PORTAL_CAPITAL => MicroJumpField,
        EFFECT_MODULE_BONUS_BREACHER_POD_DAMAGE_CONTROL => BreachControl,
        EFFECT_COMMAND_BURST_ARMOR => CommandBurst { family: CommandBurstFamily::Armor },
        EFFECT_COMMAND_BURST_SHIELD => CommandBurst { family: CommandBurstFamily::Shield },
        EFFECT_COMMAND_BURST_SKIRMISH => CommandBurst { family: CommandBurstFamily::Skirmish },
        EFFECT_COMMAND_BURST_INFO => CommandBurst { family: CommandBurstFamily::Information },
        EFFECT_COMMAND_BURST_MINING => CommandBurst { family: CommandBurstFamily::Mining },
        EFFECT_TITAN_EFFECT_GENERATOR => CommandBurst { family: CommandBurstFamily::Phenomena },
        EFFECT_SIEGE_MODE => return None,
        EFFECT_TRIAGE_MODE => return None,
        EFFECT_TRIAGE_MODE_7 => return None,
        EFFECT_AFTERBURNER | EFFECT_MICROWARPDRIVE => Propulsion,
        EFFECT_BASTION |
        EFFECT_SACRIBIS_BASTION |
        EFFECT_INDUSTRIAL_COMPACT_CORE |
        EFFECT_INDUSTRIAL_CORE |
        EFFECT_SIEGE |
        EFFECT_TRIAGE |
        EFFECT_STELLIAN_TRIAGE |
        // A clone vat bay's accepted activation publishes the actor facility;
        // its speed, warp and cloak limits remain modifier rows on the fit.
        EFFECT_CLONE_JUMP_ACCEPTING | EFFECT_CYNO_GENERATION => Modifiers,
        id if id == EFFECT_ONLINE as i32 => Online,
        EFFECT_JUMP_PORTAL | EFFECT_JUMP_PORTAL_BO => Modifiers,
        _ if has_modifiers => Modifiers,
        _ => return None,
    })
}

#[cfg(all(test, feature = "tests-effects"))]
mod tests;
