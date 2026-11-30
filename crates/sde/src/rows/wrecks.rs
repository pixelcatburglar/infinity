//! Native wreck group/race and explicit hull projections.
pub struct WreckRow { pub group_key: String, pub race_key: Option<String>, pub type_id: Option<String> }
pub struct TypeWreckRow { pub type_id: i32, pub wreck_type_id: i32 }
