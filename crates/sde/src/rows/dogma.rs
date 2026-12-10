//! Canonical typed dogma projections; database decoding remains in the server DAO.
pub struct AttributeRow {
    pub attribute_id: i32,
    pub name: Option<String>,
    pub default_value: Option<f64>,
    pub stackable: Option<bool>,
    pub high_is_good: Option<bool>,
}
pub struct EffectRow {
    pub effect_id: i32,
    pub name: Option<String>,
    pub guid: Option<String>,
    pub effect_category: Option<i32>,
    pub duration_attribute_id: Option<i32>,
    pub fitting_usage_chance_attribute_id: Option<i32>,
    pub is_offensive: bool, pub is_assistance: bool,
    pub disallow_auto_repeat: bool, pub electronic_chance: bool, pub propulsion_chance: bool,
    pub discharge_attribute_id: Option<i32>, pub range_attribute_id: Option<i32>,
    pub falloff_attribute_id: Option<i32>, pub tracking_attribute_id: Option<i32>,
    pub resistance_attribute_id: Option<i32>,
}
pub struct ModifierRow {
    pub effect_id: i32, pub func: String, pub domain: String,
    pub op: i32, pub modified: i32, pub modifying: i32,
    pub group: Option<i32>, pub skill: Option<i32>,
}
