//! Persistent workforce configuration and committed network projections.
//! Mirrors workforce/client/data_types.py; ownership remains in sov_systems.
//! No population balance, power transfer or upgrade production is represented.
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Configuration {
    Inactive,
    Transit,
    Import { sources: Vec<i64> },
    Export { destination: Option<i64>, amount: i64 },
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum State {
    Inactive,
    Transit,
    Import { sources: Vec<(i64, i64)> },
    Export { destination: Option<i64>, amount: i64 },
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HubView {
    pub hub: i64,
    pub system: i64,
    pub configuration: Configuration,
    pub state: State,
}
