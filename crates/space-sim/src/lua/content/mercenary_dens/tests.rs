//! Shipped economic compilation, immutable history and real static-data refusal.
use super::*;

#[test]
fn shipped_economy_floors_yields_and_retains_original_terms() {
    use infinity_core::consts::{CATEGORY_SKILL, mercenary_dens::GROUP_MERCENARY_DEN};
    let source = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/lua/content/mercenary_dens/policy.lua"));
    let bytes = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/lua/content/mercenary_dens/data/policy.json"));
    let mut authored: serde_json::Value = serde_json::from_slice(bytes).unwrap();
    // This database-free test isolates economics; the patrol test below uses
    // the real SDE rather than synthetic combat dogma or published NPC flags.
    authored["patrols"] = serde_json::json!([]);
    let bytes = serde_json::to_vec(&authored).unwrap();
    let ids: Vec<i32> = authored["den_types"].as_array().unwrap().iter().map(|v| i32::try_from(v.as_i64().unwrap()).unwrap()).collect();
    let skill = i32::try_from(authored["skill_type"].as_i64().unwrap()).unwrap();
    let product = i32::try_from(authored["infomorph_type"].as_i64().unwrap()).unwrap();
    let mut sde = infinity_sde::testing::empty(crate::sde::dbuff::BINDING_BYTES, crate::tests::SUPER_WEAPON_CONTENT);
    sde.types = infinity_sde::types::Types::from_rows(ids.iter().copied().chain([skill, product]).map(|id| infinity_sde::rows::types::TypeRow {
        type_id: id, group_id: ids.contains(&id).then_some(GROUP_MERCENARY_DEN), category_id: (id == skill).then_some(CATEGORY_SKILL),
        name: None, lower_name: None, mass: None, capacity: ids.contains(&id).then_some(3000.0), volume: Some(if id == product { 0.1 } else { 50.0 }),
        radius: None, portion_size: Some(1), base_price: None, published: Some(true), market_group_id: None, race_id: None, icon_id: None, ship_class: None, meta_level: None,
    }).collect(), vec![], vec![], vec![], vec![], vec![]);
    let config = LuaConfig::default();
    let version = authored["version"].as_str().unwrap().to_owned();
    let compiled = compile(&Lua::new(), source, &bytes, &version, &config, &sde).unwrap();
    assert_eq!(compiled.stages.iter().map(|stage| (stage.yield_min, stage.yield_max)).collect::<Vec<_>>(), [(65, 100), (68, 105), (71, 110), (74, 115), (78, 120)]);
    assert_eq!(compiled.stages.iter().map(|stage| stage.workforce_percent).collect::<Vec<_>>(), [0, 0, 10, 20, 40]);
    assert_eq!((compiled.capacity, compiled.activation_seconds, compiled.evolution_seconds, compiled.production_seconds), (30000, 600, 17280, 3600));
    assert_eq!((compiled.reinforcement_seconds, compiled.jitter_seconds), (86400, 10800));
    let data = retained_data(bytes.to_vec(), compiled.clone()).unwrap();
    let row = super::super::package_row(NAMESPACE.into(), version.clone(), Vec::new(), source.to_vec(), data).unwrap();
    authored["version"] = serde_json::json!("replacement");
    authored["base_yield_min"] = serde_json::json!(66);
    let replacement = compile(&Lua::new(), source, &serde_json::to_vec(&authored).unwrap(), "replacement", &config, &sde).unwrap();
    assert_eq!(replacement.stages[0].yield_min, 66);
    let mut disabled = config;
    disabled.enabled = false;
    assert_eq!(decode_retained(&row, &disabled).unwrap(), compiled);
    authored["capacity"] = serde_json::json!(30001);
    assert!(compile(&Lua::new(), source, &serde_json::to_vec(&authored).unwrap(), "replacement", &disabled, &sde).is_err());
}

#[tokio::test]
#[ignore = "requires a dedicated initialized database with the complete SDE"]
async fn seneschal_patrol_uses_real_zero_bounty_npcs_and_retains_roster() {
    use infinity_core::consts::{CATEGORY_ENTITY, dogma::ATTR_ENTITY_KILL_BOUNTY};
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = crate::sde::load(&db).await.unwrap();
    let source = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/lua/content/mercenary_dens/policy.lua"));
    let bytes = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/lua/content/mercenary_dens/data/policy.json"));
    let mut authored: serde_json::Value = serde_json::from_slice(bytes).unwrap();
    let version = authored["version"].as_str().unwrap().to_owned();
    let config = LuaConfig::default();
    let policy = compile(&Lua::new(), source, bytes, &version, &config, &sde).unwrap();
    assert!(policy.patrols.iter().all(|patrol| patrol.den_type != 85230));
    let patrol = policy.patrols.iter().find(|patrol| patrol.den_type == 85980).unwrap();
    assert_eq!(patrol.ships.iter().map(|ship| (ship.type_id, ship.count)).collect::<Vec<_>>(), [(78891, 1), (78895, 1)]);
    assert!(sde.npc_corporations.get(patrol.corporation).is_some());
    let row = super::super::package_row(NAMESPACE.into(), version.clone(), Vec::new(), source.to_vec(), retained_data(bytes.to_vec(), policy.clone()).unwrap()).unwrap();
    authored["version"] = serde_json::json!("replacement-patrol");
    authored["patrols"][0]["ships"][0]["count"] = serde_json::json!(2);
    let replacement = compile(&Lua::new(), source, &serde_json::to_vec(&authored).unwrap(), "replacement-patrol", &config, &sde).unwrap();
    assert_eq!(replacement.patrols[0].ships[0].count, 2);
    assert_eq!(decode_retained(&row, &config).unwrap(), policy);
    // A real bounty-bearing NPC is forbidden in this defensive roster.
    let paid = sde.types.iter().find(|ty| ty.category_id == Some(CATEGORY_ENTITY)
        && ty.attribute(ATTR_ENTITY_KILL_BOUNTY).is_some_and(|bounty| bounty > 0.0)).unwrap();
    authored["patrols"][0]["ships"][0]["type_id"] = serde_json::json!(paid.type_id);
    assert!(compile(&Lua::new(), source, &serde_json::to_vec(&authored).unwrap(), "replacement-patrol", &config, &sde).is_err());
}
