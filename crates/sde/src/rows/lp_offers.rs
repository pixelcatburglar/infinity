//! Canonical LP-offer projection; requirement JSON is decoded by the dataset.
pub struct OfferRow {
    pub corporation_id: i64,
    pub offer_id: i64,
    pub type_id: i32,
    pub quantity: i32,
    pub lp_cost: i64,
    pub isk_cost: i64,
    pub ak_cost: i64,
    pub required_items: String,
}
