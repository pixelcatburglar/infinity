//! Retained authored method catalogue and exact normalized configuration operands.
//! Static labels and parameter constraints originate in the resident contribution
//! metadata. Authored publication rules do not create missing gameplay producers.
use serde::{Deserialize, Serialize};
use crate::lua::content::corporation_projects::model::{Filter, Method};
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub(crate) struct Version { pub major: u32, pub minor: u32, pub patch: u32 }
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct MatcherEntry { pub value_type: String, pub values: Vec<String> }
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum ParameterValue { Matcher(Vec<MatcherEntry>), Options(Vec<String>), Boolean(bool), Delivery { item_type: Vec<MatcherEntry>, locations: Vec<MatcherEntry> } }
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ParameterConfiguration { pub key: String, pub value: Option<ParameterValue> }
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Configuration { pub method: Option<String>, pub version: Option<Version>, pub parameters: Vec<ParameterConfiguration>, pub wire: Vec<u8> }
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct OptionDefinition { pub value: Option<i64>, pub title: i64 }
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Parameter {
    pub key: String, pub kind: String, pub optional: bool, pub max_entries: u32,
    pub title: i64, pub description: i64, pub icon: String,
    pub filters: std::collections::BTreeMap<String, Filter>,
    pub options: std::collections::BTreeMap<String, OptionDefinition>,
    pub default_option: Option<String>,
    pub boolean_labels: Option<(i64,i64)>,
    pub subparameters: Vec<Parameter>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Definition {
    pub name: String, pub engine_method: Method, pub published: bool,
    pub producer: String, pub refusal: Option<String>, pub unit: Option<i64>,
    pub title: i64, pub description: i64, pub progress: Option<i64>,
    pub target: Option<i64>, pub reward: Option<i64>, pub icon: String,
    pub content_tags: Vec<String>, pub parameters: Vec<Parameter>,
    pub scalar_bits: Option<(u64,u64,u64)>, pub limit_fields_enabled: bool,
    pub unset_description: i64,
}
