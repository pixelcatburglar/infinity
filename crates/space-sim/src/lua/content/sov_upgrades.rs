//! Public sovereignty upgrade terms compiled once by the shared Lua Registry.
//! Mirrors the upgrade/fuel messengers; retained packages freeze resolved SDE
//! references. Transactions and actors consume these definitions without Lua.
use std::collections::BTreeSet;
use infinity_config::lua::LuaConfig;
use mlua::{Lua, Value};
use serde::{Deserialize, Serialize};

mod integer_keys;

pub(crate) const NAMESPACE: &str = "sov_upgrades";
pub(super) const COMPILER_IDENTITY: &str = "sov-upgrades-v1";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Definitions {
    pub version: String,
    pub upgrades: Vec<UpgradeDefinition>,
    pub sources: Vec<String>,
    pub drone_regions: Vec<i64>,
    pub drone_faction: i64,
}
impl Definitions {
    pub(crate) fn upgrade(&self, type_id: i32) -> Option<&UpgradeDefinition> {
        self.upgrades.iter().find(|upgrade| upgrade.type_id == type_id)
    }
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct UpgradeDefinition {
    pub type_id: i32,
    pub power_required: i64,
    pub power_produced: i64,
    pub workforce_required: i64,
    pub workforce_produced: i64,
    pub fuel: Vec<FuelRequirement>,
    pub mutually_exclusive_group: Option<String>,
    pub effects: Vec<Effect>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct FuelRequirement { pub type_id: i32, pub per_hour: i64, pub startup: i64 }
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SystemTarget { Ship, ShieldBooster, ArmorRepairer, Overheat, WarpSpeed }
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SiteFamily { MinorThreat, MajorThreat, Mining, Exploration }
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Facility { CynosuralNavigation, CynosuralSuppression, AdvancedLogistics, SupercapitalConstruction }
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Effect {
    SystemModifier { attribute_id: Option<i32>, operation: i32, value: f64, target: SystemTarget },
    Site { family: SiteFamily, tier: i32, count: i64, respawn_seconds: i64,
        first_spawn_seconds: i64, min_jumps: i32, max_jumps: i32, mineral: Option<String>,
        selection: SiteSelection },
    Facility { facility: Facility },
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SiteSelection {
    pub dungeon_names: Vec<String>,
    pub security: [f64; 2],
    pub faction: Option<i64>,
    pub radius_m: [f64; 2],
    pub spawn_chance: f64,
    #[serde(default)] pub candidates: Vec<i64>,
    pub escalation: Option<SiteEscalation>,
    #[serde(default)] pub scan_ease: f64,
    #[serde(default, deserialize_with = "integer_keys::deserialize")] pub scan_ease_by_difficulty: std::collections::BTreeMap<i64, f64>,
    #[serde(default)] pub lifetime_seconds: i64,
    #[serde(default, deserialize_with = "integer_keys::deserialize")] pub candidate_regions: std::collections::BTreeMap<i64, Vec<i64>>,
    #[serde(default, skip_serializing)] region_rules: Vec<RegionRule>,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SiteEscalation {
    pub chance: f64,
    pub dungeon_names: Vec<String>,
    #[serde(default)] pub candidates: Vec<i64>,
    #[serde(default)] pub lifetime_seconds: i64,
    #[serde(default)] pub signature_kind: Option<SignatureKind>,
    /// Flat fallback pool; candidates also includes every declared route target.
    #[serde(default)] pub default_candidates: Vec<i64>,
    #[serde(default, deserialize_with = "integer_keys::deserialize")] pub by_source: std::collections::BTreeMap<i64, Vec<i64>>,
    #[serde(default, skip_serializing)] source_routes: Vec<SourceRoute>,
}
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SignatureKind { Data, Relic, Mining }
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
struct SourceRoute { source_dungeon_names: Vec<String>, dungeon_names: Vec<String> }
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
struct RegionRule { dungeon_names: Vec<String>, regions: Vec<i64> }
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Authored {
    version: String, sources: Vec<String>, drone_regions: Vec<i64>, drone_dungeon_names: Vec<String>,
    site_policy: SitePolicy, upgrades: Vec<serde_json::Value>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SitePolicy {
    lifetime_seconds: i64, escalation_lifetime_seconds: i64,
    anomaly_scan_ease: f64, exploration_scan_ease: f64,
    #[serde(deserialize_with = "integer_keys::deserialize")]
    exploration_scan_ease_by_difficulty: std::collections::BTreeMap<i64, f64>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Retained { authored: Vec<u8>, compiled: Definitions }
fn invalid(detail: impl std::fmt::Display) -> mlua::Error { mlua::Error::runtime(format!("invalid sovereignty upgrades: {detail}")) }
fn resolve_type(sde: &infinity_sde::Sde, name: &str) -> mlua::Result<i32> {
    let mut matches = sde.types.iter().filter(|ty| ty.name.as_deref() == Some(name) && ty.published == Some(true));
    let id = matches.next().ok_or_else(|| invalid(format!("missing published type {name}")))?.type_id;
    if matches.next().is_some() { return Err(invalid(format!("ambiguous type {name}"))); }
    Ok(id)
}
pub(super) fn compile(lua: &Lua, source: &[u8], data: &[u8], version: &str, config: &LuaConfig, sde: &infinity_sde::Sde) -> mlua::Result<Definitions> {
    let authored: Authored = serde_json::from_slice(data).map_err(mlua::Error::external)?;
    let input = super::super::json::decode(lua, serde_json::from_slice(data).map_err(mlua::Error::external)?, NAMESPACE, 0)?;
    let source = std::str::from_utf8(source).map_err(mlua::Error::external)?;
    let wrapper = format!("local input = ...; local policy = (function()\n{source}\nend)(); return policy.Compile(input)");
    let Value::String(strategy) = super::policy::run_closed(lua, &wrapper, config, (input,), None)? else { return Err(invalid("Compile result")); };
    if strategy.to_str()?.as_ref() != "priority_forward_local_only" { return Err(invalid("allocation strategy")); }
    let drone_candidates = resolve_dungeons(sde, &authored.drone_dungeon_names, None, true)?;
    let drone_factions: BTreeSet<_> = drone_candidates.into_iter().map(|id| sde.dungeons.get(id).and_then(|dungeon| dungeon.faction_id)
        .ok_or_else(|| invalid("drone candidate without native faction"))).collect::<mlua::Result<_>>()?;
    let Some(&drone_faction) = drone_factions.first().filter(|&&faction| faction > 0 && drone_factions.len() == 1) else {
        return Err(invalid("ambiguous native drone dungeon faction"));
    };
    let mut definitions = Definitions { version: authored.version, sources: authored.sources, drone_regions: authored.drone_regions, drone_faction, upgrades: Vec::new() };
    if definitions.drone_regions.iter().any(|region| sde.map.region(*region).is_none()) { return Err(invalid("drone region reference")); }
    for mut row in authored.upgrades {
        let fields = row.as_object_mut().ok_or_else(|| invalid("upgrade object"))?;
        let name = fields.remove("name").and_then(|v| v.as_str().map(str::to_owned)).ok_or_else(|| invalid("upgrade name"))?;
        fields.insert("type_id".into(), resolve_type(sde, &name)?.into());
        if let Some(fuels) = fields.get_mut("fuel").and_then(|v| v.as_array_mut()) {
            for fuel in fuels {
                let name = fuel.as_object_mut().and_then(|v| v.remove("name")).and_then(|v| v.as_str().map(str::to_owned)).ok_or_else(|| invalid("fuel name"))?;
                fuel["type_id"] = resolve_type(sde, &name)?.into();
            }
        }
        if let Some(effects) = fields.get_mut("effects").and_then(|v| v.as_array_mut()) {
            for effect in effects {
                if let Some(selection) = effect.get_mut("selection").and_then(|selection| selection.as_object_mut()) {
                    if let Some(faction) = selection.get("faction").filter(|faction| !faction.is_null()) {
                        if faction.as_str() != Some("drone") { return Err(invalid("expected symbolic drone faction selector")); }
                        selection.insert("faction".into(), definitions.drone_faction.into());
                    }
                }
                if let Some(name) = effect.as_object_mut().and_then(|v| v.remove("attribute_name")) {
                    let name = name.as_str().ok_or_else(|| invalid("attribute name"))?;
                    let mut matches = sde.dogma.attributes_by_name(name);
                    let id = matches.next().ok_or_else(|| invalid(format!("missing attribute {name}")))?.attribute_id;
                    if matches.next().is_some() { return Err(invalid("ambiguous dogma attribute")); }
                    effect["attribute_id"] = id.into();
                }
            }
        }
        let mut upgrade: UpgradeDefinition = serde_json::from_value(row).map_err(mlua::Error::external)?;
        for effect in &mut upgrade.effects {
            if let Effect::Site { family, selection, .. } = effect {
                let exploration = *family == SiteFamily::Exploration;
                selection.scan_ease = if exploration { authored.site_policy.exploration_scan_ease } else { authored.site_policy.anomaly_scan_ease };
                selection.scan_ease_by_difficulty = if exploration { authored.site_policy.exploration_scan_ease_by_difficulty.clone() } else { Default::default() };
                selection.lifetime_seconds = authored.site_policy.lifetime_seconds;
                selection.candidates = resolve_dungeons(sde, &selection.dungeon_names, selection.faction, *family != SiteFamily::Mining)?;
                for rule in std::mem::take(&mut selection.region_rules) {
                    if rule.regions.is_empty() || rule.regions.iter().any(|region| sde.map.region(*region).is_none()) { return Err(invalid("candidate region reference")); }
                    for id in resolve_dungeons(sde, &rule.dungeon_names, None, true)? {
                        if !selection.candidates.contains(&id) || selection.candidate_regions.insert(id, rule.regions.clone()).is_some() {
                            return Err(invalid("overlapping or out-of-pool candidate region rule"));
                        }
                    }
                }
                if let Some(escalation) = &mut selection.escalation {
                    escalation.lifetime_seconds = authored.site_policy.escalation_lifetime_seconds;
                    escalation.candidates = resolve_dungeons(sde, &escalation.dungeon_names, selection.faction, *family != SiteFamily::Mining)?;
                    if *family == SiteFamily::Mining { escalation.signature_kind = Some(SignatureKind::Mining); }
                    escalation.default_candidates = escalation.candidates.clone();
                    for route in std::mem::take(&mut escalation.source_routes) {
                        let sources = resolve_dungeons(sde, &route.source_dungeon_names, None, true)?;
                        let targets = resolve_dungeons(sde, &route.dungeon_names, None, true)?;
                        for source in sources {
                            if !selection.candidates.contains(&source) || escalation.by_source.insert(source, targets.clone()).is_some() {
                                return Err(invalid("overlapping or out-of-pool escalation source"));
                            }
                        }
                        escalation.candidates.extend(targets);
                    }
                    escalation.candidates.sort_unstable();
                    escalation.candidates.dedup();
                }
            }
        }
        definitions.upgrades.push(upgrade);
    }
    validate(&definitions, version)?;
    Ok(definitions)
}
fn resolve_dungeons(sde: &infinity_sde::Sde, names: &[String], faction: Option<i64>, complete: bool) -> mlua::Result<Vec<i64>> {
    let mut matched = complete.then(|| vec![false; names.len()]);
    let mut candidates = Vec::new();
    for dungeon in sde.dungeons.iter().filter(|dungeon| faction.is_none_or(|faction| dungeon.faction_id == Some(faction))) {
        let Some(name) = dungeon.name_id.and_then(|id| sde.localization.english(id)).map(str::trim) else { continue; };
        let mut selected = false;
        for (index, pattern) in names.iter().enumerate() {
            if pattern.strip_suffix('*').map_or(pattern == name, |prefix| name.starts_with(prefix)) {
                selected = true;
                if let Some(matched) = &mut matched { matched[index] = true; }
            }
        }
        if selected { candidates.push(dungeon.id); }
    }
    candidates.sort_unstable();
    candidates.dedup();
    if candidates.is_empty() || matched.as_ref().is_some_and(|matched| matched.iter().any(|found| !found)) {
        return Err(invalid(format!("incomplete published dungeon selector {names:?}")));
    }
    Ok(candidates)
}
/// Validate all live and retained selector references against the one active
/// dungeon package. Sites already spawned retain their own content version.
pub(in crate::lua) fn validate_layouts(content: &super::ContentDefinitions, canonical: &super::CanonicalPackages, config: &LuaConfig) -> anyhow::Result<()> {
    let Some(package) = content.packages.get(super::exploration_dungeons::NAMESPACE) else {
        anyhow::bail!("upgrade sites require an exploration dungeon package");
    };
    let super::PackageDomain::ExplorationDungeons(layouts) = &package.domain else { anyhow::bail!("invalid dungeon package"); };
    let check = |definitions: &Definitions| -> anyhow::Result<()> {
        for upgrade in &definitions.upgrades {
            for effect in &upgrade.effects {
                if let Effect::Site { selection, .. } = effect {
                    for id in selection.candidates.iter().chain(selection.escalation.iter().flat_map(|escalation| &escalation.candidates)) {
                        let layout = layouts.sites.get(id).ok_or_else(|| anyhow::anyhow!("upgrade {} in {} references dungeon {id} without a playable layout", upgrade.type_id, definitions.version))?;
                        anyhow::ensure!(layout.loot_choices.iter().chain(layout.rooms.iter().flat_map(|room| &room.objects)
                            .filter_map(|object| object.loot.as_ref()).flat_map(|loot| &loot.choices))
                            .all(|choice| choice.regions.iter().all(|region| definitions.drone_regions.contains(region))),
                            "upgrade {} in {} references dungeon {id} with an unsupported drone reward region", upgrade.type_id, definitions.version);
                    }
                }
            }
        }
        Ok(())
    };
    if let Some(package) = content.packages.get(NAMESPACE) {
        if let super::PackageDomain::SovUpgrades(definitions) = &package.domain { check(definitions)?; }
    }
    for entry in canonical.values().filter(|entry| entry.row.namespace == NAMESPACE) {
        if let Some(package) = &entry.package {
            if let super::PackageDomain::SovUpgrades(definitions) = &package.domain { check(definitions)?; }
        } else { check(&decode_retained(&entry.row, config)?)?; }
    }
    Ok(())
}
fn validate(definitions: &Definitions, version: &str) -> mlua::Result<()> {
    if version.is_empty() || definitions.version != version || definitions.upgrades.is_empty() || definitions.sources.is_empty() { return Err(invalid("identity or empty catalogue")); }
    let mut ids = BTreeSet::new();
    let mut resource_totals = [0_i64; 4];
    let mut fuel_totals = std::collections::BTreeMap::<i32, [i64; 2]>::new();
    for upgrade in &definitions.upgrades {
        if upgrade.type_id <= 0 || !ids.insert(upgrade.type_id)
            || [upgrade.power_required, upgrade.power_produced, upgrade.workforce_required, upgrade.workforce_produced].iter().any(|v| *v < 0)
            || upgrade.fuel.len() > 1 || upgrade.fuel.iter().any(|v| v.type_id <= 0 || v.per_hour < 0 || v.startup < 0) { return Err(invalid("upgrade costs or identity")); }
        for (total, value) in resource_totals.iter_mut().zip([upgrade.power_required, upgrade.power_produced, upgrade.workforce_required, upgrade.workforce_produced]) {
            *total = total.checked_add(value).ok_or_else(|| invalid("catalogue resource aggregate overflow"))?;
        }
        for fuel in &upgrade.fuel {
            let totals = fuel_totals.entry(fuel.type_id).or_default();
            totals[0] = totals[0].checked_add(fuel.per_hour).ok_or_else(|| invalid("catalogue fuel rate overflow"))?;
            totals[1] = totals[1].checked_add(fuel.startup).ok_or_else(|| invalid("catalogue startup aggregate overflow"))?;
        }
        for effect in &upgrade.effects {
            match effect {
                Effect::SystemModifier { attribute_id, value, target, operation } => {
                    if !value.is_finite() || if *target == SystemTarget::Overheat {
                        attribute_id.is_some() || *operation != infinity_core::consts::dogma::operations::OP_POST_PERCENT
                    } else if *target == SystemTarget::WarpSpeed {
                        *attribute_id != Some(infinity_core::consts::dogma::ATTR_WARP_SPEED_MULTIPLIER)
                            || *operation != infinity_core::consts::dogma::operations::OP_MOD_ADD
                    } else { attribute_id.is_none_or(|id| id <= 0) } { return Err(invalid("system modifier")); }
                }
                Effect::Site { tier, count, respawn_seconds, first_spawn_seconds, min_jumps, max_jumps, selection, .. } => {
                    if *tier <= 0 || *count <= 0 || *respawn_seconds <= 0 || *first_spawn_seconds < 0 || *min_jumps < 0 || max_jumps < min_jumps
                        || selection.dungeon_names.is_empty() || !selection.security.iter().chain(&selection.radius_m).all(|v| v.is_finite())
                        || selection.security[0] > selection.security[1] || selection.radius_m[0] < 0.0 || selection.radius_m[1] < selection.radius_m[0]
                        || !(0.0..=1.0).contains(&selection.spawn_chance) || selection.candidates.is_empty()
                        || !selection.scan_ease.is_finite() || !(0.0..=1.0).contains(&selection.scan_ease) || selection.scan_ease == 0.0
                        || selection.scan_ease_by_difficulty.iter().any(|(difficulty, ease)| *difficulty <= 0 || !ease.is_finite() || *ease <= 0.0 || *ease > 1.0)
                        || selection.lifetime_seconds <= 0 || selection.lifetime_seconds.checked_mul(infinity_core::consts::FILETIME_SECOND).is_none()
                        || selection.candidate_regions.iter().any(|(id, regions)| !selection.candidates.contains(id) || regions.is_empty())
                        || selection.escalation.as_ref().is_some_and(|escalation| !(0.0..=1.0).contains(&escalation.chance) || escalation.candidates.is_empty()
                            || escalation.signature_kind.is_none() || escalation.default_candidates.is_empty()
                            || escalation.default_candidates.iter().any(|id| !escalation.candidates.contains(id))
                            || escalation.by_source.iter().any(|(source, targets)| !selection.candidates.contains(source) || targets.is_empty()
                                || targets.iter().any(|id| !escalation.candidates.contains(id)))
                            || escalation.lifetime_seconds <= 0 || escalation.lifetime_seconds.checked_mul(infinity_core::consts::FILETIME_SECOND).is_none()) { return Err(invalid("site selection")); }
                }
                _ => {}
            }
        }
    }
    Ok(())
}
pub(super) fn retained_data(authored: Vec<u8>, compiled: Definitions) -> mlua::Result<Vec<u8>> {
    serde_json::to_vec(&Retained { authored, compiled }).map_err(mlua::Error::external)
}
pub(super) fn rebuild(_lua: &Lua, _source: &[u8], data: &[u8], version: &str, _config: &LuaConfig) -> mlua::Result<Definitions> {
    let retained: Retained = serde_json::from_slice(data).map_err(mlua::Error::external)?;
    validate(&retained.compiled, version)?;
    Ok(retained.compiled)
}
pub(crate) fn decode_retained(row: &super::pack::PackageData, config: &LuaConfig) -> anyhow::Result<Definitions> {
    super::verify_row(row, config.data_file_limit_bytes)?;
    anyhow::ensure!(row.namespace == NAMESPACE, "invalid upgrade namespace");
    let retained: Retained = serde_json::from_slice(&row.data)?;
    validate(&retained.compiled, &row.version)?;
    Ok(retained.compiled)
}
#[cfg(all(test, feature = "tests-lua"))]
mod tests;
