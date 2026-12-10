//! Startup unbinding costs from sde_native.soulbounditemunbindconfig.
//! Mirrors soulBound/fsd/ItemUnbindConfig.py:GetUnbindItem: a type override wins
//! over the default. Instance state and material consumption are not modeled here.
use std::collections::HashMap;
use serde::Deserialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
pub struct UnbindRule {
    #[serde(rename = "typeID")]
    pub type_id: i32,
    pub amount: i64,
}

#[derive(Deserialize)]
struct Config {
    #[serde(rename = "defaultUnbindItem")]
    default: UnbindRule,
    #[serde(rename = "unbindSoulBoundItems")]
    overrides: HashMap<i32, UnbindRule>,
}

pub struct SoulBound {
    default: UnbindRule,
    overrides: HashMap<i32, UnbindRule>,
}
impl SoulBound {
    pub fn from_rows(rows: Vec<String>, exists: impl Fn(i32) -> bool) -> anyhow::Result<Self> {
        anyhow::ensure!(rows.len() == 1, "expected one soul-bound unbinding configuration");
        let config: Config = serde_json::from_str(&rows[0])?;
        for rule in std::iter::once(&config.default).chain(config.overrides.values()) {
            anyhow::ensure!(rule.type_id > 0 && rule.amount > 0 && exists(rule.type_id), "invalid soul-bound unbinding material");
        }
        anyhow::ensure!(config.overrides.keys().all(|id| *id > 0 && exists(*id)), "unknown soul-bound unbinding override type");
        Ok(Self { default: config.default, overrides: config.overrides })
    }
    pub fn rule(&self, type_id: i32) -> Option<UnbindRule> {
        (type_id > 0).then(|| self.overrides.get(&type_id).copied().unwrap_or(self.default))
    }
}

#[cfg(test)]
mod tests;
