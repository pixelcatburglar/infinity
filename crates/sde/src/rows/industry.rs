//! Canonical startup industry blueprint and station-operation projections.
//! Fields mirror the typed SDE projections consumed by client `industry`.
//! Database decoding and unsupported activities remain outside this module.

pub struct Head { pub blueprint: i32, pub activity: i32, pub time: Option<f64>, pub max_production_limit: i32 }
pub struct Part { pub blueprint: i32, pub activity: i32, pub part: String, pub type_id: i32, pub quantity: i64, pub level: i32, pub probability: f64 }
pub struct Operation { pub operation_id: i64, pub services: Vec<i32> }
