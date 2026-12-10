//! Immutable campaign parameters and low-frequency, capability-closed Lua plans.
//! Calendar windows and legal candidates are authoritative Rust snapshots; Lua has
//! no clock, RNG, SQL or actor access. Historical pre-campaign packages cannot plan campaigns.
use infinity_service::call::{db_err, CallError};
use mlua::Value;
use serde::Deserialize;
use crate::lua::content::{PackageDomain, PinnedPolicy};

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Authored {
    reinforcement_seconds: i64,
    initial_nodes: i64,
    score_per_node: i64,
    initial_defender_score: i64,
    growth_seconds: i64,
    growth_probability: f64,
    per_system_limit: i64,
    total_limit: i64,
}

#[derive(Clone, Debug)]
pub(crate) struct CampaignPolicy {
    pub reinforcement_ticks: i64,
    pub initial_nodes: i64,
    pub score_per_node: i64,
    pub initial_defender_score: i64,
    pub growth_ticks: i64,
    pub growth_probability: f64,
    pub per_system_limit: i64,
    pub total_limit: i64,
}

impl Authored {
    pub(super) fn compile(self) -> mlua::Result<CampaignPolicy> {
        let ticks = |seconds: i64| seconds.checked_mul(infinity_core::consts::FILETIME_SECOND)
            .filter(|ticks| *ticks > 0).ok_or_else(|| mlua::Error::runtime("invalid campaign duration"));
        if self.initial_nodes <= 0 || self.initial_nodes > self.total_limit || self.per_system_limit <= 0
            || self.total_limit < self.per_system_limit || !(1..=100).contains(&self.score_per_node)
            || !(1..100).contains(&self.initial_defender_score) || !self.growth_probability.is_finite()
            || !(0.0..=1.0).contains(&self.growth_probability) {
            return Err(mlua::Error::runtime("invalid campaign policy"));
        }
        Ok(CampaignPolicy { reinforcement_ticks: ticks(self.reinforcement_seconds)?, initial_nodes: self.initial_nodes,
            score_per_node: self.score_per_node, initial_defender_score: self.initial_defender_score,
            growth_ticks: ticks(self.growth_seconds)?, growth_probability: self.growth_probability,
            per_system_limit: self.per_system_limit, total_limit: self.total_limit })
    }
}

impl PinnedPolicy {
    pub(crate) fn campaign(&self) -> Result<&CampaignPolicy, CallError> {
        match &self.package.domain {
            PackageDomain::Sovereignty(values) => values.campaign.as_ref(),
            _ => None,
        }.ok_or_else(|| db_err(anyhow::anyhow!("campaign policy unavailable in pinned package")))
    }

    fn campaign_plan(&self, operation: &str, input: mlua::Table) -> Result<Value, CallError> {
        self.campaign()?;
        let source = std::str::from_utf8(&self.package.row.source).map_err(db_err)?;
        let wrapper = format!("local operation, input, policy = ...\nlocal exports = (function()\n{source}\nend)()\nreturn exports.Campaign(operation,input,policy)");
        let p = self.campaign()?;
        let policy = self.registry.lua.create_table().map_err(db_err)?;
        policy.set("per_system_limit", p.per_system_limit).map_err(db_err)?;
        policy.set("total_limit", p.total_limit).map_err(db_err)?;
        policy.set("growth_probability", p.growth_probability).map_err(db_err)?;
        super::run_closed(&self.registry.lua, &wrapper, &self.package.config, (operation, input, policy), None).map_err(db_err)
    }

    pub(crate) fn campaign_start(&self, window_start: i64, window_end: i64, entropy: f64) -> Result<i64, CallError> {
        entropy_valid(entropy)?;
        if window_end <= window_start { return Err(db_err(anyhow::anyhow!("invalid campaign window"))); }
        let input = self.registry.lua.create_table().map_err(db_err)?;
        // Return a relative offset: modern FILETIME timestamps exceed Lua's exact floating integer range.
        input.set("length", window_end.checked_sub(window_start).ok_or_else(|| db_err(anyhow::anyhow!("campaign window overflow")))?).map_err(db_err)?;
        input.set("entropy", entropy).map_err(db_err)?;
        let offset: i64 = match self.campaign_plan("reinforce", input)? {
            Value::Integer(offset) => offset,
            _ => return Err(db_err(anyhow::anyhow!("invalid campaign time plan"))),
        };
        let due = window_start.checked_add(offset).filter(|due| *due >= window_start && *due < window_end)
            .ok_or_else(|| db_err(anyhow::anyhow!("campaign time plan outside window")))?;
        Ok(due)
    }

    pub(crate) fn campaign_spawn(&self, candidates: &[(i64, i64)], total: i64, entropy: f64, growth: bool) -> Result<Option<i64>, CallError> {
        entropy_valid(entropy)?;
        if total < 0 || candidates.iter().any(|(id, count)| *id <= 0 || *count < 0) {
            return Err(db_err(anyhow::anyhow!("invalid campaign candidate snapshot")));
        }
        let lua = &self.registry.lua;
        let input = lua.create_table().map_err(db_err)?;
        let systems = lua.create_table().map_err(db_err)?;
        for (index, (system, count)) in candidates.iter().enumerate() {
            let row = lua.create_table().map_err(db_err)?;
            row.set("system", *system).map_err(db_err)?;
            row.set("count", *count).map_err(db_err)?;
            systems.set(index + 1, row).map_err(db_err)?;
        }
        input.set("systems", systems).map_err(db_err)?;
        input.set("total", total).map_err(db_err)?;
        input.set("entropy", entropy).map_err(db_err)?;
        input.set("growth", growth).map_err(db_err)?;
        let per_system_limit = self.campaign()?.per_system_limit;
        match self.campaign_plan("spawn", input)? {
            Value::Nil => Ok(None),
            Value::Integer(system) if total < self.campaign()?.total_limit && candidates.iter().any(|(id, count)| *id == system && *count < per_system_limit) => Ok(Some(system)),
            _ => Err(db_err(anyhow::anyhow!("campaign selected an illegal system"))),
        }
    }
}

fn entropy_valid(entropy: f64) -> Result<(), CallError> {
    if entropy.is_finite() && (0.0..1.0).contains(&entropy) { Ok(()) }
    else { Err(db_err(anyhow::anyhow!("campaign entropy must be in [0,1)"))) }
}

#[cfg(all(test, feature = "tests-services"))]
mod tests;
