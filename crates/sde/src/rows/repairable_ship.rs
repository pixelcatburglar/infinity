//! Native repairable-ship configuration, variation and catalogue projections.

/// One whole single-row native configuration document as JSON text.
#[derive(Clone)]
pub struct ConfigRow {
    pub data: String,
}

/// Per-type variation facts: `sde.inv_types` supplies catalog identifiers,
/// groups, categories and publication; `sde_native.types` JSON supplies parent
/// and meta fields. A parent is projected only for published types, mirroring
/// `evetypes.GetVariationParentTypeIDOrNone` reachability.
#[derive(Clone)]
pub struct VariationRow {
    pub type_id: i32,
    pub group_id: Option<i32>,
    pub category_id: Option<i32>,
    pub parent: Option<i32>,
    pub meta_level: Option<f64>,
}

/// Types whose `typeMaterials.randomizedMaterials` list is non-empty; presence
/// only, the randomized drops themselves are not projected.
#[derive(Clone)]
pub struct RandomizedMaterialRow {
    pub type_id: i32,
}

/// Every known group or category ID for unrepairable-reference validation.
#[derive(Clone)]
pub struct CatalogueRow {
    pub group_id: Option<i32>,
    pub category_id: Option<i32>,
}
