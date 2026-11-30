//! Canonical native corporation-role projections.
pub struct RoleRow { pub key: Option<String>, pub embedded_key: Option<String>, pub name: Option<String> }
pub struct GroupRow {
    pub key: Option<String>,
    pub embedded_key: Option<String>,
    pub mask: Option<i64>,
    pub applies: Option<String>,
    pub grantable: Option<String>,
    pub locational: Option<i32>,
    pub divisional: Option<i32>,
}
