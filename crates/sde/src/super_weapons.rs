//! Positional-superweapon catalogue: authored titan shapes, published
//! disruptive lances and ship-group hostile area projectors.
//! Titan rows declare their client shape and visual family. Published lances
//! and ship burst projectors are derived from their loaded dogma effects.
//! Hostile projectors use a fixed projected sphere and the effect's SDE GUID;
//! Standup structures and transportation weapons remain unsupported.
//! `arc_path_half_angle_proxy` is the single named tunable (see
//! `docs/limitations.md`); damage, timing, signature and range are supplied
//! by SDE and the actor-resident fit.

use std::collections::HashMap;

use anyhow::bail;
use serde::Deserialize;
use infinity_core::consts::dogma::{EFFECT_DOOMSDAY_BEAM_DOT, EFFECT_DOOMSDAY_CONE_DOT, EFFECT_DOOMSDAY_SLASH, disruptive_lance::EFFECT_DEBUFF_LANCE};
use super::types::Types;

/// SDE invTypes: Modular Effect Beacon, the client lance's stretch endpoint.
pub const EFFECT_BEACON_TYPE: i32 = 41233;

/// The hit-test family of one area weapon; the names match the client's
/// `doomsdayAOEShape` attribute values in `positionalControl.py:130-137`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Classification { Cylinder, Cone, Slice, Sphere }
/// The positional RPC that drives the class: `positionalControl.py:111-120`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode { Point, Slash }
/// The OnSpecialFX GUID family, resolved with the type's SDE race.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum GuidFamily { DamageBeam, SlashBeam, Cone, DisruptiveLance, HostileArea }

impl Classification {
    fn parse(raw: &str) -> Option<Self> {
        match raw { "cylinder" => Some(Self::Cylinder), "cone" => Some(Self::Cone), "slice" => Some(Self::Slice), _ => None }
    }
    /// The only activation mode the class accepts.
    fn mode(self) -> Mode {
        match self { Self::Cylinder | Self::Cone | Self::Sphere => Mode::Point, Self::Slice => Mode::Slash }
    }
    /// The dogma effect this class fires; SDE `dgmEffects` IDs.
    fn effect(self) -> i32 {
        match self { Self::Cylinder => EFFECT_DOOMSDAY_BEAM_DOT, Self::Cone => EFFECT_DOOMSDAY_CONE_DOT, Self::Slice => EFFECT_DOOMSDAY_SLASH,
            Self::Sphere => unreachable!("sphere effects come from published module dogma") }
    }
    /// The only visual GUID family the class presents.
    fn family(self) -> GuidFamily {
        match self { Self::Cylinder => GuidFamily::DamageBeam, Self::Slice => GuidFamily::SlashBeam, Self::Cone => GuidFamily::Cone,
            Self::Sphere => GuidFamily::HostileArea }
    }
}
impl Mode {
    fn parse(raw: &str) -> Option<Self> {
        match raw { "point" => Some(Self::Point), "slash" => Some(Self::Slash), _ => None }
    }
}
impl GuidFamily {
    fn parse(raw: &str) -> Option<Self> {
        match raw { "SWDamageBeam" => Some(Self::DamageBeam), "SWSlashBeam" => Some(Self::SlashBeam), "SuperWeaponCone" => Some(Self::Cone), _ => None }
    }
    /// Whether the family's GUIDs carry a racial suffix (`SWDamageBeam{race}`,
    /// `SWSlashBeam{race}`); the cone family is race-free.
    fn needs_race(self) -> bool { !matches!(self, Self::Cone | Self::HostileArea) }
}

/// One admitted positional superweapon type.
pub struct Definition {
    pub type_id: i32,
    pub classification: Classification,
    pub mode: Mode,
    pub family: GuidFamily,
    /// The derived dogma effect this type fires.
    pub effect: i32,
    /// The type's SDE race, resolved at load; absent under test fixtures that
    /// skip type validation.
    pub race_id: Option<i32>,
}

/// SDE invTypes raceID → the client effect-GUID racial suffix.
pub fn race_suffix(race: Option<i32>) -> Option<&'static str> {
    match race? {
        1 => Some("Caldari"),
        2 => Some("Minmatar"),
        4 => Some("Amarr"),
        8 => Some("Gallente"),
        _ => None,
    }
}

/// The immutable catalogue, indexed by module type ID.
pub struct SuperWeapons {
    defs: Vec<Definition>,
    by_type: HashMap<i32, usize>,
    arc_path_half_angle_proxy: f64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawContent { arc_path_half_angle_proxy: f64, weapons: Vec<RawWeapon> }
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawWeapon { type_id: i32, classification: String, mode: String, guid_family: String }

impl SuperWeapons {
    /// Parse and validate the supplied catalogue against the loaded types:
    /// every row must name a real type carrying its derived effect, and a
    /// racial GUID family requires a resolvable SDE race.
    pub fn load(content: &str, types: &Types) -> anyhow::Result<Self> {
        let mut this = Self::parse(content)?;
        // The effect owns disruptive-lance admission, not the titan content
        // catalogue: unpublished prototypes never become player weapons.
        for ty in types.iter().filter(|ty| ty.published == Some(true)
            && ty.effects().iter().any(|effect| effect.effect_id == EFFECT_DEBUFF_LANCE)) {
            let Some(beacon) = types.get(EFFECT_BEACON_TYPE) else { bail!("disruptive lance requires effect beacon type") };
            if beacon.group_id.is_none() || beacon.category_id.is_none()
                || beacon.fit_attribute(infinity_core::consts::dogma::ATTR_RADIUS).is_none() {
                bail!("disruptive lance effect beacon lacks scene attributes");
            }
            let index = this.defs.len();
            if this.by_type.insert(ty.type_id, index).is_some() {
                bail!("disruptive lance {} duplicates titan catalogue", ty.type_id);
            }
            this.defs.push(Definition {
                type_id: ty.type_id, classification: Classification::Cylinder,
                mode: Mode::Point, family: GuidFamily::DisruptiveLance,
                effect: EFFECT_DEBUFF_LANCE, race_id: ty.race_id,
            });
        }
        for ty in types.iter().filter(|ty| ty.published == Some(true)
            && ty.group_id == Some(infinity_core::consts::dogma::hostile_area::GROUP_PROJECTOR)) {
            let Some(effect) = ty.effects().iter().find(|row|
                infinity_core::consts::dogma::hostile_area::EFFECTS.contains(&row.effect_id)) else { continue };
            let index = this.defs.len();
            if this.by_type.insert(ty.type_id, index).is_some() {
                bail!("hostile area projector {} duplicates catalogue", ty.type_id);
            }
            this.defs.push(Definition { type_id: ty.type_id, classification: Classification::Sphere,
                mode: Mode::Point, family: GuidFamily::HostileArea, effect: effect.effect_id, race_id: ty.race_id });
        }
        for def in &mut this.defs {
            let Some(ty) = types.get(def.type_id) else { bail!("superweapon catalogue names unknown type {}", def.type_id) };
            def.race_id = ty.race_id;
            if !ty.effects().iter().any(|effect| effect.effect_id == def.effect) {
                bail!("superweapon type {} lacks derived effect {}", def.type_id, def.effect);
            }
            if def.family.needs_race() && race_suffix(ty.race_id).is_none() {
                bail!("superweapon type {} has no racial visual GUID", def.type_id);
            }
        }
        Ok(this)
    }
    /// Structural parse of the supplied content: consistent class, mode and
    /// GUID family, unique types and a positive proxy. Type rows are not
    /// consulted; server fixtures use the same validation.
    pub fn parse(content: &str) -> anyhow::Result<Self> {
        let raw: RawContent = serde_json::from_str(content)?;
        if !raw.arc_path_half_angle_proxy.is_finite() || raw.arc_path_half_angle_proxy <= 0.0 {
            bail!("superweapon arc_path_half_angle_proxy must be a positive finite value");
        }
        if raw.weapons.is_empty() { bail!("superweapon catalogue is empty"); }
        let mut defs = Vec::with_capacity(raw.weapons.len());
        let mut by_type = HashMap::with_capacity(raw.weapons.len());
        for (index, row) in raw.weapons.iter().enumerate() {
            let Some(classification) = Classification::parse(&row.classification) else { bail!("superweapon {} has invalid classification", row.type_id) };
            let Some(mode) = Mode::parse(&row.mode) else { bail!("superweapon {} has invalid mode", row.type_id) };
            let Some(family) = GuidFamily::parse(&row.guid_family) else { bail!("superweapon {} has invalid guid_family", row.type_id) };
            if mode != classification.mode() { bail!("superweapon {} mode conflicts with its classification", row.type_id); }
            if family != classification.family() { bail!("superweapon {} guid_family conflicts with its classification", row.type_id); }
            if by_type.insert(row.type_id, index).is_some() { bail!("duplicate superweapon type {}", row.type_id); }
            defs.push(Definition {
                type_id: row.type_id,
                classification,
                mode,
                family,
                effect: classification.effect(),
                race_id: None,
            });
        }
        Ok(Self { defs, by_type, arc_path_half_angle_proxy: raw.arc_path_half_angle_proxy })
    }
    /// The admitted catalogue entry of one module type, if any.
    pub fn get(&self, type_id: i32) -> Option<&Definition> {
        self.by_type.get(&type_id).map(|&index| &self.defs[index])
    }
    /// Published lances and ship projectors use the resident module's maxRange
    /// for validated point aim even when dgmEffects has no range column.
    /// Only an installed catalogue definition supplies this contract.
    pub fn fitted_range_attribute(&self, effect: i32) -> Option<i32> {
        self.defs.iter().find(|def| def.effect == effect && matches!(def.family, GuidFamily::DisruptiveLance | GuidFamily::HostileArea))
            .map(|_| infinity_core::consts::dogma::ATTR_MAX_RANGE)
    }
    /// The approved cone hit-test half-angle in degrees.
    pub fn arc_path_half_angle_proxy(&self) -> f64 { self.arc_path_half_angle_proxy }
}

#[cfg(test)]
mod tests;
