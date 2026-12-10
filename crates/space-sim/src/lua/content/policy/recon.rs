//! Startup-only Lua projection of reconnaissance targets in a sovereignty generation.
//! Authored JSON supplies target/analyzer identities and board tier; Lua selects
//! the immutable catalogue. Runtime admission reads it without Lua or database work.
//! Historical packages without this capability cannot authorize reconnaissance.

use mlua::{Lua, Table, Value};
use serde::Deserialize;
use super::super::{PackageDomain, PinnedPolicy};

/// The shared hacking board generator supports four difficulty tiers.
const MAX_BOARD_TIER: i64 = 4;

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Authored {
    hub_type_id: i32,
    board_tier: i64,
    analyzer_skills: Vec<i32>,
}

#[derive(Clone)]
pub(super) struct Target {
    type_id: i32,
    tier: i64,
    skills: Vec<i32>,
}

pub(super) fn compile(lua: &Lua, source: &[u8], config: &infinity_config::lua::LuaConfig, authored: &Authored, sde: &infinity_sde::Sde) -> mlua::Result<Vec<Target>> {
    let input = lua.create_table()?;
    input.set("hub_type_id", authored.hub_type_id)?;
    input.set("board_tier", authored.board_tier)?;
    input.set("analyzer_skills", lua.create_sequence_from(authored.analyzer_skills.iter().copied())?)?;
    let source = std::str::from_utf8(source).map_err(mlua::Error::external)?;
    let wrapper = format!("local input = ...; local exports = (function()\n{source}\nend)(); return exports.Recon(input)");
    let Value::Table(output) = super::run_closed(lua, &wrapper, config, input, None)? else {
        return Err(mlua::Error::runtime("recon projection must be a target list"));
    };
    let mut targets: Vec<Target> = Vec::new();
    for value in output.sequence_values::<Table>() {
        let value = value?;
        let target = Target { type_id: value.get("type_id")?, tier: value.get("tier")?, skills: value.get::<Table>("skills")?.sequence_values::<i32>().collect::<mlua::Result<_>>()? };
        if sde.types.get(target.type_id).is_none() || !(1..=MAX_BOARD_TIER).contains(&target.tier) || target.skills.is_empty()
            || target.skills.iter().any(|skill| !matches!(*skill, infinity_core::consts::SKILL_HACKING | infinity_core::consts::SKILL_ARCHAEOLOGY))
            || targets.iter().any(|other| other.type_id == target.type_id) {
            return Err(mlua::Error::runtime("invalid reconnaissance target"));
        }
        targets.push(target);
    }
    if targets.is_empty() { return Err(mlua::Error::runtime("recon projection must not be empty")); }
    Ok(targets)
}

impl PinnedPolicy {
    pub(crate) fn recon_tier(&self, type_id: i32, skill: Option<i32>) -> Option<i64> {
        let PackageDomain::Sovereignty(values) = &self.package.domain else { return None };
        values.recon_targets.iter().find(|target| target.type_id == type_id && skill.is_some_and(|skill| target.skills.contains(&skill))).map(|target| target.tier)
    }
}
