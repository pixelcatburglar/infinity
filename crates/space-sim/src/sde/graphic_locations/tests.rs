use crate::db::Db;
#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run serially"]
async fn loads_generic_and_size_separated_station_locators() {
    crate::tests::init_config();
    let db = Db::connect(&infinity_config::deployment::DatabaseConfig {
        schema_on_start: false, ..crate::tests::database::test_database()
    }).await.unwrap();
    let sde = crate::sde::load(&db).await.unwrap();
    let mut generic = false;
    let mut sized = false;
    for station in sde.map.stations() {
        let Some(id) = station.type_id.and_then(|id| i32::try_from(id).ok()) else { continue; };
        let locators = sde.graphic_locations.get(id);
        if !locators.is_empty() && locators.iter().all(|l| l.category == "undockPoint") { generic = true; }
        if locators.iter().any(|l| l.category == "undockPointSmall") && locators.iter().any(|l| l.category == "undockPointLarge") && locators.iter().any(|l| l.category == "undockPointCapital") { sized = true; }
        for locator in locators {
            assert!(locator.position.iter().chain(locator.direction.iter()).all(|v| v.is_finite()));
            assert_ne!(locator.direction, [0.0; 3]);
        }
    }
    assert!(generic && sized, "expected both generic and size-separated NPC station locators");
}
