//! Canonical typed inventory projections used by the immutable type index.
pub struct TypeRow {
    pub type_id: i32,
    pub group_id: Option<i32>,
    pub category_id: Option<i32>,
    /// Native `isisGroupID`, distinct from the inventory group.
    pub ship_class: Option<i32>,
    pub name: Option<String>,
    pub lower_name: Option<String>,
    pub mass: Option<f64>,
    pub capacity: Option<f64>,
    pub volume: Option<f64>,
    pub radius: Option<f64>,
    pub portion_size: Option<i32>,
    pub base_price: Option<f64>,
    pub meta_level: Option<i64>,
    pub published: Option<bool>,
    pub market_group_id: Option<i32>,
    pub race_id: Option<i32>,
    pub icon_id: Option<i32>,
}
pub struct GroupRow { pub group_id: i32, pub category_id: Option<i32>, pub name: Option<String>, pub lower_name: Option<String> }
pub struct CategoryRow { pub category_id: i32, pub name: Option<String> }
pub struct AttributeRow { pub type_id: i32, pub attribute_id: i32, pub value: f64 }
pub struct EffectRow { pub type_id: i32, pub effect_id: i32, pub is_default: bool }
pub struct MaterialRow { pub type_id: i32, pub material_type_id: i32, pub quantity: Option<i64> }
