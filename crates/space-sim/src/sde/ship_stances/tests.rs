//! Deployed-SDE coverage through the public stance table and validation adapter.
use super::*;
use crate::db::Db;
use infinity_core::consts::dogma::ATTR_STANCE_SWITCH_TIME;
use infinity_sde::ship_stances::HULL_STANCES;

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run serially"]
async fn deployed_sde_covers_every_hull_mode_and_effect_source() {
    crate::tests::init_config();
    let db = Db::connect(&infinity_config::deployment::DatabaseConfig {
        schema_on_start: false, ..crate::tests::database::test_database()
    }).await.unwrap();
    let (types, dogma) = tokio::try_join!(crate::sde::types::load(&db), crate::sde::dogma::load(&db)).unwrap();
    validate(&types, &dogma).unwrap();
    let mut resolved = Vec::new();
    for stances in HULL_STANCES.iter() {
        resolved.push(types.attribute(stances.hull_type, ATTR_STANCE_SWITCH_TIME)
            .or_else(|| dogma.attribute(ATTR_STANCE_SWITCH_TIME).and_then(|a| a.default_value)).unwrap());
        for &(_, mode) in &stances.modes {
            let mut sources = std::collections::HashSet::new();
            for type_effect in types.get(mode).unwrap().effects() {
                for modifier in dogma.effect(type_effect.effect_id).unwrap().modifiers() {
                    assert!(dogma.attribute(modifier.modified).is_some());
                    sources.insert(modifier.modifying);
                }
            }
            assert!(!sources.is_empty(), "mode {mode} modifies nothing");
        }
    }
    assert!(resolved.iter().map(|v| v.to_bits()).collect::<std::collections::HashSet<_>>().len() > 1, "every hull resolved the same switch time");
}
