//! Real native rows and type references exercise the public crate constructor.
use super::*;
use infinity_sde::{crates::Unavailable, rows::crates::NativeRow};
use serde_json::json;

// Uses actual type existence checks, while all crate rows and policy content are synthetic.
#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run serially"]
async fn parsed_sources_merge_without_overwriting_native_authority() {
    crate::tests::init_config();
    let db = crate::db::Db::connect(&infinity_config::deployment::DatabaseConfig {
        schema_on_start: false, ..crate::tests::database::test_database()
    }).await.unwrap();
    let types = crate::sde::types::load(&db).await.unwrap();
    let actual_catalogue = Crates::from_rows(infinity_storage::dao::sde::crates::load(&db).await.unwrap(), "", &types).unwrap();
    let native_choices: Vec<_> = actual_catalogue.iter()
        .filter(|d| d.preview(true, None).is_ok_and(|rewards| !rewards.is_empty()))
        .map(|d| d.type_id).collect();
    assert!(native_choices.len() >= 4, "expected the native choice crates");
    for id in native_choices {
        assert!(!actual_catalogue.get(id).unwrap().preview(true, None).unwrap().is_empty());
    }
    let ids: Vec<i32> = types.iter().map(|t| t.type_id).filter(|id| *id > 0).take(12).collect();
    assert_eq!(ids.len(), 12);
    let row = |key: &str, data| NativeRow { key: key.into(), data };
    let rows = vec![
        row("choice-a", json!({"typeID":ids[0],"fixedCustomLootItems":[{"loottypeid":ids[8],"lootcount":2,"lootsoulbound":true}]})),
        row("choice-b", json!({"typeID":ids[0],"nameID":123,"fixedCustomLootItems":[{"loottypeid":ids[8],"lootcount":2,"lootsoulbound":true}]})),
        row("fixed", json!({"typeID":ids[1],"fixedLootItems":[ids[9]]})),
        row("empty", json!({"typeID":ids[2]})),
        row("special", json!({"typeID":ids[3],"skillBundleID":1})),
        row("conflict-a", json!({"typeID":ids[4],"fixedLootItems":[ids[8]]})),
        row("conflict-b", json!({"typeID":ids[4],"fixedLootItems":[ids[9]]})),
        row("native-only", json!({"typeID":ids[5],"fixedCustomLootItems":[{"loottypeid":ids[10],"lootcount":1,"lootsoulbound":false}]})),
    ];
    let mut policy_ids = vec![ids[0], ids[1], ids[2], ids[4], ids[6]];
    policy_ids.sort_unstable();
    let text = policy_ids.iter().map(|id| format!(r#"{{"type_id":{id},"mode":"fixed_all","entries":[{{"type_id":{},"quantity":4}}]}}"#, ids[11])).collect::<Vec<_>>().join("\n");
    let catalogue = Crates::from_rows(rows, &text, &types).unwrap();
    assert_eq!(catalogue.get(ids[0]).unwrap().preview(true, None), Ok(vec![(ids[8], 2)]));
    assert_eq!(catalogue.get(ids[0]).unwrap().preview(false, None), Ok(vec![]));
    assert_eq!(catalogue.get(ids[1]).unwrap().preview(false, None), Ok(vec![(ids[9], 1)]));
    assert_eq!(catalogue.get(ids[2]).unwrap().preview(false, None), Ok(vec![(ids[11], 4)]));
    assert_eq!(catalogue.get(ids[3]).unwrap().preview(false, None), Err(Unavailable::Metadata));
    assert_eq!(catalogue.get(ids[4]).unwrap().preview(false, None), Ok(vec![(ids[11], 4)]));
    assert_eq!(catalogue.get(ids[4]).unwrap().preview(true, None), Ok(vec![]));
    assert_eq!(catalogue.get(ids[5]).unwrap().preview(true, None), Ok(vec![(ids[10], 1)]));
    assert_eq!(catalogue.get(ids[6]).unwrap().preview(false, None), Ok(vec![(ids[11], 4)]));
    assert_eq!(catalogue.get(ids[6]).unwrap().preview(true, None), Ok(vec![]));
}
