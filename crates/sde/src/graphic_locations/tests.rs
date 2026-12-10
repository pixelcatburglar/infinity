use super::*;

fn row(id: i32, json: &str) -> dao::GraphicLocationRow {
    dao::GraphicLocationRow { type_id: id, directional_locators: json.into() }
}

#[test]
fn parses_locators_and_rejects_invalid_vectors() {
    let data = GraphicLocations::from_rows(vec![row(1, r#"[{"name":"synthetic","category":"undockPointSmall","position":[1,2,3],"direction":[0,0,2]}]"#), row(2, "[]"), row(3, "null")]).unwrap();
    assert_eq!(data.get(1)[0].position, [1.0, 2.0, 3.0]);
    assert_eq!(data.get(1)[0].direction, [0.0, 0.0, 2.0]);
    assert_eq!(data.get(1)[0].category, "undockPointSmall");
    assert_eq!(data.get(1)[0].name.as_deref(), Some("synthetic"));
    assert!(data.get(2).is_empty()); assert!(data.get(3).is_empty()); assert!(data.get(4).is_empty());
    for json in ["{}", "[{}]", r#"[{"category":"x","position":[0,0],"direction":[0,0,1]}]"#, r#"[{"category":"x","position":[0,0,0],"direction":[0,0,0]}]"#, r#"[{"category":"x","position":[0,0,0],"direction":[0,"bad",1]}]"#, r#"[{"category":"x","position":[1e400,0,0],"direction":[0,0,1]}]"#] {
        assert!(GraphicLocations::from_rows(vec![row(1, json)]).is_err(), "{json}");
    }
}

#[test]
fn spawn_point_keeps_name_and_zero_direction() {
    let data = GraphicLocations::from_rows(vec![row(1, r#"[{"name":"siloPlacement","category":"graphicSpawnPoint","position":[1,2,3],"direction":[0,0,0]}]"#)]).unwrap();
    let locator = &data.get(1)[0];
    assert_eq!(locator.name.as_deref(), Some("siloPlacement"));
    assert_eq!(locator.position, [1.0, 2.0, 3.0]);
    assert_eq!(locator.direction, [0.0; 3]);
}
