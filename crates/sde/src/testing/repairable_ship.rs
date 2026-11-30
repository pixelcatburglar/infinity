//! Isolated minimal valid recovery configuration for shared server fixtures.
//! Parser validation and formula assertions live with the lower model.
use crate::{
    compression::Compression, industry::Industry, repairable_ship::RepairableShip,
    rows::{compression::CompressionRow, repairable_ship::{ConfigRow, VariationRow}}, types::Types,
};

pub fn empty() -> RepairableShip {
    let types = Types::from_rows(vec![], vec![], vec![], vec![], vec![], vec![]);
    let industry = Industry::from_rows(vec![], vec![], vec![]);
    let compression = Compression::from_rows(vec![CompressionRow { source: Some("1".into()), output: Some("2".into()) }],
        |id| matches!(id, 1 | 2)).expect("valid synthetic compression pair");
    let defaults = serde_json::json!({
        "repairDuration": 1, "defaultServiceLife": 1, "estPricePercentage": 1,
        "defaultShipRepairDuration": 1, "defaultMaxReduceServiceLife": 1, "manufacturingTimePercentage": 1,
        "defaultRefurbishedComponentDropChance": 1, "defaultRefurbishedComponentDropMaxNum": 1,
        "defaultRefurbishedComponentDropMinNum": 1, "defaultRefurbishedComponentAddServiceLifeValue": 1
    });
    let config = serde_json::json!({"repairableShipGroups": {}, "repairableShipTypes": {}, "defaultRepairableConfig": defaults});
    let components = serde_json::json!({"typeRefurbishedComponents": {"1": 2}});
    let exclusions = serde_json::json!({"unrepairableCategories": [], "unrepairableGroups": [], "unrepairableTypes": []});
    let variations = [1, 2].into_iter().map(|type_id| VariationRow {
        type_id, group_id: None, category_id: None, parent: None, meta_level: None,
    }).collect();
    RepairableShip::from_rows(vec![ConfigRow { data: config.to_string() }], vec![ConfigRow { data: components.to_string() }],
        vec![ConfigRow { data: exclusions.to_string() }], variations, vec![], vec![], &types, &industry, &compression)
        .expect("valid synthetic recovery configuration")
}
