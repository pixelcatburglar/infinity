//! Authored repeated-object placement and startup type selection. Native objects
//! use singleton defaults; existing-server authoring uses the same placements with
//! explicit security, difficulty, count and resource-volume rules. No source flag
//! selects a separate runtime implementation.
use serde::{Deserialize, Serialize};
use infinity_core::vector::V3;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Distribution {
    pub copies: [i64; 2],
    pub distance: [f64; 2],
    pub vertical: f64,
    pub quantity: [f64; 2],
    pub quantity_is_volume: bool,
    pub radius_base: [f64; 2],
    pub radius_volume_scale: f64,
    pub radius_limits: [f64; 2],
    pub minimum_unit_volume: f64,
    pub configuration: Option<ResourceConfiguration>,
    pub selections: Vec<Selection>,
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ResourceConfiguration { Ore, Ice, Gas }
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Selection {
    pub security: [f64; 2],
    pub classes: Vec<i64>,
    pub difficulty: [i64; 2],
    pub type_names: Vec<String>,
    pub group_names: Vec<String>,
    pub ore_variants: bool,
    pub published: bool,
    pub container: Option<ContainerSelection>,
    #[serde(default)]
    pub candidates: Vec<i32>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ContainerSelection {
    pub prefix: String,
    pub skill: i32,
    pub maximum_tier: f64,
    pub allow_name_contains: bool,
    pub group: i32,
}

impl Distribution {
    pub(super) fn configure(&mut self) {
        if self.configuration.is_none() { return; }
        let policy = &infinity_config::game().mining;
        match self.configuration {
            Some(ResourceConfiguration::Ore) => { self.copies = policy.ore_rocks; self.quantity = policy.ore_rock_m3; }
            Some(ResourceConfiguration::Ice) => { self.copies = policy.ice_rocks; self.quantity = policy.ice_rock_units.map(|value| value as f64); }
            Some(ResourceConfiguration::Gas) => { self.copies = policy.gas_clouds; self.quantity = policy.gas_cloud_m3; }
            None => {}
        }
        self.configuration = None;
    }
    pub(super) fn validate(&self) -> bool {
        self.copies[0] > 0 && self.copies[1] >= self.copies[0]
            && [self.distance, self.quantity, self.radius_base, self.radius_limits].into_iter().all(|range|
                range.iter().all(|value| value.is_finite() && *value >= 0.0) && range[1] >= range[0])
            && self.vertical.is_finite() && self.vertical >= 0.0
            && self.radius_volume_scale.is_finite() && self.radius_volume_scale >= 0.0
            && self.minimum_unit_volume.is_finite() && self.minimum_unit_volume > 0.0
            && self.selections.iter().all(|selection| !selection.candidates.is_empty()
                && selection.security.iter().all(|value| value.is_finite())
                && selection.security[0] <= selection.security[1] && selection.difficulty[0] <= selection.difficulty[1])
    }
}

pub(super) fn resolve(selection: &mut Selection, sde: &infinity_sde::Sde) -> mlua::Result<()> {
    if !selection.candidates.is_empty() { return Ok(()); }
    let tiers: Vec<_> = sde.dogma.attributes_by_name("tierDifficulty").map(|attribute| attribute.attribute_id).collect();
    let hackable: Vec<_> = sde.dogma.attributes_by_name("hackable").map(|attribute| attribute.attribute_id).collect();
    for ty in sde.types.iter() {
        if selection.published && ty.published != Some(true) { continue; }
        let name = ty.name.as_deref().unwrap_or("");
        let group = ty.group_id.and_then(|id| sde.types.group(id)).and_then(|group| group.name.as_deref()).unwrap_or("");
        if let Some(container) = &selection.container {
            if ty.group_id != Some(container.group)
                || !(name.starts_with(&format!("{} ", container.prefix)) || (container.allow_name_contains && name.contains(&container.prefix)))
                || crate::services::hacking::required_analyzer_skill(ty).map_err(|error| mlua::Error::runtime(format!("{error:?}")))? != Some(container.skill) { continue; }
            if tiers.len() > 1 { return Err(mlua::Error::runtime("multiple tierDifficulty attributes")); }
            if tiers.first().and_then(|id| ty.attribute(*id)).unwrap_or(1.0) > container.maximum_tier { continue; }
            for _ in hackable.iter().filter(|id| ty.attribute(**id).is_some()) { selection.candidates.push(ty.type_id); }
        } else if selection.type_names.iter().any(|candidate| candidate == name)
            || (selection.group_names.iter().any(|candidate| candidate == group)
                && (!selection.ore_variants || (ty.category_id == Some(infinity_core::consts::CATEGORY_ASTEROID)
                    && (name == group || name.strip_prefix(group).is_some_and(|suffix| suffix == " II-Grade" || suffix == " III-Grade"))))) {
            selection.candidates.push(ty.type_id);
        }
    }
    Ok(())
}

/// Generic placement around an authored point; every random value is drawn before
/// the durable operation starts. Native singleton geometry has zero displacement.
pub(crate) fn position(origin: V3, offset: V3, distance: [f64; 2], vertical: f64, minimum: f64) -> V3 {
    let distance = (if distance[0] == distance[1] { distance[0] } else {
        distance[0] + crate::services::rand01() * (distance[1] - distance[0])
    }).max(minimum);
    let direction = if distance == 0.0 { [0.0; 3] } else { crate::services::rand_dir() };
    [origin[0] + offset[0] + direction[0] * distance,
        origin[1] + offset[1] + direction[1] * distance * vertical,
        origin[2] + offset[2] + direction[2] * distance]
}

/// Retained procedural batch geometry. It is unrelated to NPC dogma/loadouts.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct EncounterPlacement {
    pub base_distance: f64,
    pub jitter: f64,
    pub vertical: f64,
    pub angle_jitter: f64,
    pub wave_index: u32,
    pub total_plans: u32,
}

// The author's UTF-16 integer hash, streamed through the standard formatter so
// numeric instance identities and encounter keys need no temporary strings.
#[derive(Clone, Copy, Default)]
struct LayoutHash(u32);
impl std::fmt::Write for LayoutHash {
    fn write_str(&mut self, value: &str) -> std::fmt::Result {
        for code in value.encode_utf16() {
            self.0 = (self.0 ^ u32::from(code)).wrapping_mul(0x045d_9f3b);
            self.0 ^= self.0 >> 16;
        }
        Ok(())
    }
}

/// Stable original-policy draw for a durable site's authored object instance.
/// Reuse the layout hash, including room/object/copy identity and purpose domains.
pub(crate) fn object_sample(instance: i64, room: i64, object: i64, copy: i64, purpose: &str) -> f64 {
    use std::fmt::Write;
    let mut hash = LayoutHash::default();
    write!(hash, "instance:{instance}:room:{room}:object:{object}:copy:{copy}:{purpose}").expect("infallible layout hash");
    f64::from(hash.0) / (f64::from(u32::MAX) + 1.0)
}

impl EncounterPlacement {
    pub(super) fn validate(&self) -> bool {
        [self.base_distance, self.jitter, self.vertical, self.angle_jitter].iter()
            .all(|value| value.is_finite() && *value >= 0.0)
            && (self.base_distance + self.jitter).is_finite() && self.wave_index > 0 && self.total_plans > 0
    }
    fn angle(&self) -> f64 {
        f64::from((self.wave_index - 1) % self.total_plans) / f64::from(self.total_plans) * std::f64::consts::PI * 2.0
    }
    pub(crate) fn offset(&self, instance: i64, key: &str) -> V3 {
        use std::fmt::Write;
        let index = self.wave_index - 1;
        let mut prefix = LayoutHash::default();
        write!(prefix, "instance:{instance}:{key}:encounter:").expect("infallible layout hash");
        let sample = |axis: &str| {
            let mut hash = prefix;
            write!(hash, "{axis}:{index}").expect("infallible layout hash");
            (f64::from(hash.0 % 2001) - 1000.0) / 1000.0
        };
        let distance = self.base_distance + sample("distance") * self.jitter;
        let angle = self.angle() + sample("angle") * self.angle_jitter;
        [angle.cos() * distance, sample("vertical") * self.vertical, angle.sin() * distance]
    }
    /// Full possible batch-centre envelope, not this instance's random sample.
    pub(super) fn bounds(&self) -> [V3; 2] {
        let angle = self.angle();
        let (low, high) = (angle - self.angle_jitter, angle + self.angle_jitter);
        let mut ranges = [[low.cos().min(high.cos()), low.cos().max(high.cos())],
            [low.sin().min(high.sin()), low.sin().max(high.sin())]];
        if self.angle_jitter >= std::f64::consts::PI {
            ranges = [[-1.0, 1.0]; 2];
        } else {
            for (quarter, point) in [[1.0, 0.0], [0.0, 1.0], [-1.0, 0.0], [0.0, -1.0]].into_iter().enumerate() {
                if (quarter as f64 * std::f64::consts::FRAC_PI_2 - low).rem_euclid(std::f64::consts::TAU) <= self.angle_jitter * 2.0 {
                    for axis in 0..2 {
                        ranges[axis][0] = ranges[axis][0].min(point[axis]);
                        ranges[axis][1] = ranges[axis][1].max(point[axis]);
                    }
                }
            }
        }
        let distances = [self.base_distance - self.jitter, self.base_distance + self.jitter];
        let mut bounds = [[0.0, -self.vertical, 0.0], [0.0, self.vertical, 0.0]];
        for (axis, range) in [0, 2].into_iter().zip(ranges) {
            let products = [range[0] * distances[0], range[0] * distances[1], range[1] * distances[0], range[1] * distances[1]];
            bounds[0][axis] = products.into_iter().fold(f64::INFINITY, f64::min);
            bounds[1][axis] = products.into_iter().fold(f64::NEG_INFINITY, f64::max);
        }
        bounds
    }
}
