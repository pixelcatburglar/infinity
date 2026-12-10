//! Immutable native contribution-method metadata for goal configuration.
//! Client readers include `goals/client/contributionMethods.py`.
//! Reads `sde_native.contributionmethods` once; goal progress is not implemented here.
use std::collections::HashMap;
use anyhow::{ensure, Context};
use serde::{Deserialize, Serialize};
use crate::rows::contribution_methods as dao;

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Method {
    #[serde(rename = "_key")]
    pub key: String,
    #[serde(rename = "titleID")]
    pub title_id: i64,
    #[serde(rename = "descriptionID")]
    pub description_id: i64,
    #[serde(rename = "progressDescriptionID")]
    pub progress_description_id: Option<i64>,
    #[serde(rename = "rewardingDescriptionID")]
    pub rewarding_description_id: Option<i64>,
    #[serde(rename = "targetValueDescriptionID")]
    pub target_value_description_id: Option<i64>,
    pub unit: Option<i64>,
    pub icon: String,
    #[serde(default)]
    pub content_tags: Vec<String>,
    #[serde(default)]
    pub parameters: Vec<Parameter>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Parameter {
    pub parameter_key: String,
    pub parameter_type: String,
    pub is_required: u8,
    pub max_entries: Option<u32>,
    pub title: String,
    pub info: String,
    pub icon: String,
}

pub struct ContributionMethods { methods: HashMap<String, Method> }

impl ContributionMethods {
    pub fn get(&self, key: &str) -> Option<&Method> { self.methods.get(key) }

    pub fn from_rows(rows: Vec<dao::Row>) -> anyhow::Result<Self> {
        let mut methods = HashMap::with_capacity(rows.len());
        for row in rows {
            let key = row.key.context("contribution method key missing")?;
            let method: Method = serde_json::from_str(&row.data).context("invalid contribution method metadata")?;
            ensure!(!key.is_empty() && key == method.key, "contribution method key mismatch");
            ensure!(method.title_id > 0 && method.description_id > 0, "invalid contribution method localization reference");
            ensure!([method.progress_description_id, method.rewarding_description_id, method.target_value_description_id, method.unit].into_iter().flatten().all(|id| id > 0), "invalid contribution method metadata reference");
            ensure!(method.parameters.iter().all(|p| !p.parameter_key.is_empty() && !p.parameter_type.is_empty() && p.is_required <= 1 && p.max_entries.is_none_or(|n| n > 0)), "invalid contribution method parameter");
            ensure!(methods.insert(key, method).is_none(), "duplicate contribution method");
        }
        Ok(Self { methods })
    }
}

#[cfg(test)] mod tests;
