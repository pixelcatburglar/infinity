//! Native static type-list membership projection.
pub struct TypeList {
    pub id: i64,
    pub included_types: Vec<i32>,
    pub included_groups: Vec<i32>,
    pub included_categories: Vec<i32>,
    pub excluded_types: Vec<i32>,
    pub excluded_groups: Vec<i32>,
    pub excluded_categories: Vec<i32>,
}
