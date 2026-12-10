//! Real shipped Lua/JSON compilation and VM-free retained obligation restoration.
use super::*;
#[test]
fn authored_cost_changes_do_not_reprice_retained_upgrades() {
    let source = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/lua/content/sov_upgrades/policy.lua"));
    let mut authored: serde_json::Value = serde_json::from_slice(include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/lua/content/sov_upgrades/data/policy.json"))).unwrap();
    let upgrade = authored["upgrades"].as_array().unwrap().iter().find(|row| row["name"] == "Power Monitoring Division 1").unwrap().clone();
    authored["upgrades"] = serde_json::json!([upgrade]);
    authored["drone_regions"] = serde_json::json!([]);
    authored["drone_dungeon_names"] = serde_json::json!(["synthetic drone"]);
    let mut sde = infinity_sde::testing::empty(crate::sde::dbuff::BINDING_BYTES, crate::tests::SUPER_WEAPON_CONTENT);
    sde.localization = infinity_sde::localization::Localization::from_rows(vec![infinity_sde::localization::LocalizedText {
        id: 1, text: Some(" synthetic drone ".into()),
    }], vec![]);
    sde.dungeons = infinity_sde::dungeons::Dungeons::from_rows(vec![infinity_sde::dungeons::Dungeon {
        id: 1, name_id: Some(1), has_name: true, difficulty: None, faction_id: Some(1), archetype: Some(24), gated: false,
    }]);
    sde.types = infinity_sde::types::Types::from_rows(["Power Monitoring Division 1", "Superionic Ice"].into_iter().enumerate().map(|(index, name)| infinity_sde::rows::types::TypeRow {
        type_id: i32::try_from(index + 1).unwrap(), group_id: None, category_id: None, name: Some(name.into()), lower_name: Some(name.to_lowercase()),
        mass: None, capacity: None, volume: Some(1.0), radius: None, portion_size: Some(1), base_price: None, published: Some(true), market_group_id: None, race_id: None, icon_id: None,
        ship_class: None, meta_level: None,
    }).collect(), vec![], vec![], vec![], vec![], vec![]);
    let config = LuaConfig::default();
    let version = authored["version"].as_str().unwrap().to_owned();
    let bytes = serde_json::to_vec(&authored).unwrap();
    let compiled = compile(&Lua::new(), source, &bytes, &version, &config, &sde).unwrap();
    let installed = compiled.upgrade(1).unwrap();
    assert_eq!((installed.power_produced, installed.workforce_required, installed.fuel[0].startup), (200, 2500, 1770));
    let retained = retained_data(bytes, compiled.clone()).unwrap();
    let row = super::super::package_row(NAMESPACE.into(), version.clone(), Vec::new(), source.to_vec(), retained).unwrap();
    authored["version"] = serde_json::json!("replacement");
    authored["upgrades"][0]["fuel"][0]["startup"] = serde_json::json!(2000);
    let replacement = compile(&Lua::new(), source, &serde_json::to_vec(&authored).unwrap(), "replacement", &config, &sde).unwrap();
    assert_eq!(replacement.upgrade(1).unwrap().fuel[0].startup, 2000);
    let mut disabled = config;
    disabled.enabled = false;
    assert_eq!(decode_retained(&row, &disabled).unwrap(), compiled);
    authored["upgrades"][0]["mutually_exclusive_group"] = serde_json::json!("not_conversion");
    assert!(compile(&Lua::new(), source, &serde_json::to_vec(&authored).unwrap(), "replacement", &disabled, &sde).is_err());
}

#[tokio::test]
#[ignore = "requires a dedicated initialized database with the complete SDE"]
async fn published_catalogue_resolves_all_families_and_stability_attributes() {
    use std::sync::Arc;
    use infinity_core::consts::{CATEGORY_SHIP, dogma::{ATTR_BASE_WARP_SPEED, ATTR_WARP_SPEED_MULTIPLIER, operations::{OP_POST_MUL, OP_POST_PERCENT}}};
    use infinity_dogma::Key;
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = Arc::new(crate::sde::load(&db).await.unwrap());
    let source = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/lua/content/sov_upgrades/policy.lua"));
    let data = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/lua/content/sov_upgrades/data/policy.json"));
    let definitions = Arc::new(compile(&Lua::new(), source, data, "2026.11-public-1", &LuaConfig::default(), &sde).unwrap());
    assert_eq!(definitions.upgrades.len(), 44);
    let retained = retained_data(data.to_vec(), definitions.as_ref().clone()).unwrap();
    let row = super::super::package_row(NAMESPACE.into(), definitions.version.clone(), Vec::new(), source.to_vec(), retained).unwrap();
    let mut disabled = LuaConfig::default();
    disabled.enabled = false;
    let rebuilt = rebuild(&Lua::new(), source, &row.data, &row.version, &disabled).unwrap();
    let decoded = decode_retained(&row, &disabled).unwrap();
    assert_eq!(&rebuilt, definitions.as_ref());
    assert_eq!(&decoded, definitions.as_ref());
    for (original, restored) in definitions.upgrades.iter().flat_map(|upgrade| &upgrade.effects)
        .zip(decoded.upgrades.iter().flat_map(|upgrade| &upgrade.effects)) {
        if let (Effect::Site { selection: original, .. }, Effect::Site { selection: restored, .. }) = (original, restored) {
            assert_eq!(restored.scan_ease_by_difficulty, original.scan_ease_by_difficulty);
            assert_eq!(restored.candidate_regions, original.candidate_regions);
            if let (Some(original), Some(restored)) = (&original.escalation, &restored.escalation) {
                assert_eq!(restored.by_source, original.by_source);
            }
        }
    }
    for effect in definitions.upgrades.iter().flat_map(|upgrade| &upgrade.effects) {
        if let Effect::Site { family, selection, .. } = effect {
            assert_eq!(selection.lifetime_seconds, 86400);
            if *family == SiteFamily::Exploration {
                assert_eq!(selection.scan_ease, 0.5);
                assert_eq!(selection.scan_ease_by_difficulty.get(&4), Some(&0.4));
            } else {
                assert_eq!(selection.scan_ease, 1.0);
                assert!(selection.scan_ease_by_difficulty.is_empty());
            }
            if let Some(escalation) = &selection.escalation {
                assert_eq!(escalation.lifetime_seconds, 86400);
                assert!(!escalation.candidates.is_empty());
                assert!(escalation.signature_kind.is_some());
                assert!(!escalation.default_candidates.is_empty());
                if escalation.signature_kind == Some(SignatureKind::Data) {
                    assert_eq!(selection.candidate_regions.len(), 12);
                    assert_eq!(escalation.default_candidates.len(), 6);
                    assert_eq!(escalation.candidates.len(), 8);
                    assert_eq!(escalation.by_source.len(), 3);
                    for (source, targets) in &escalation.by_source {
                        let source = sde.localization.english(sde.dungeons.get(*source).unwrap().name_id.unwrap()).unwrap().trim();
                        for target in targets {
                            let target = sde.localization.english(sde.dungeons.get(*target).unwrap().name_id.unwrap()).unwrap().trim();
                            if target.ends_with("DG006") { assert!(source.ends_with("DG003") || source.ends_with("DG018")); }
                            if target.ends_with("DG036") { assert!(source.ends_with("DG027")); }
                        }
                    }
                }
            }
        }
    }
    let hull = sde.types.iter().find(|ty| ty.published == Some(true) && ty.category_id == Some(CATEGORY_SHIP)
        && ty.attribute(ATTR_BASE_WARP_SPEED).is_some_and(|value| value > 0.0)).unwrap().type_id;
    let mut generators = 0;
    for definition in &definitions.upgrades {
        if !definition.effects.iter().any(|effect| matches!(effect, Effect::SystemModifier { .. })) { continue; }
        generators += 1;
        let mut actor = crate::space::System::new(1, Arc::default(), 0);
        crate::space::upgrade_effects::recover(&mut actor, crate::services::sov_upgrades::model::UpgradeEffectsSnapshot {
            hub: 1, system: 1, epoch: 1, effects_revision: 1,
            definitions: definitions.clone(), online: vec![definition.type_id], site_clocks: vec![],
        });
        let mut fit = crate::services::fit::Fit::for_space_type(sde.clone(), hull, vec![]);
        let baseline = crate::services::fit::Fit::for_space_type(sde.clone(), hull, vec![]);
        assert_eq!(actor.upgrade_modifiers().len(), definition.effects.len());
        fit.dogma.replace_system_modifiers(actor.upgrade_modifiers());
        for effect in &definition.effects {
            if let Effect::SystemModifier { attribute_id: Some(attribute), operation, value, target } = effect {
                let (actual, expected) = if *target == SystemTarget::WarpSpeed {
                    let base = fit.dogma.value(Key::Ship, ATTR_BASE_WARP_SPEED);
                    (base * fit.dogma.value(Key::Ship, ATTR_WARP_SPEED_MULTIPLIER),
                        base * baseline.dogma.value(Key::Ship, ATTR_WARP_SPEED_MULTIPLIER) + value)
                } else if *target == SystemTarget::Ship {
                    let base = baseline.dogma.value(Key::Ship, *attribute);
                    let expected = match *operation { OP_POST_MUL => base * value, OP_POST_PERCENT => base * (1.0 + value / 100.0), _ => panic!("unexpected published ship operation") };
                    (fit.dogma.value(Key::Ship, *attribute), expected)
                } else { continue; };
                assert!((actual - expected).abs() <= expected.abs().max(1.0) * 1e-9, "published generator {} attribute {attribute}", definition.type_id);
            }
        }
    }
    assert_eq!(generators, 4);
}
