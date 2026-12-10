use super::{assembly_source_change, assembly_step};
use infinity_core::consts::{IX_SINGLETON, IX_STACK_SIZE};
use marshal::Value;

mod spawn;
mod ship_stance;
mod subsystems;

#[test]
fn repeated_assembly_conserves_hulls_and_stops_after_conversion() {
    let first = assembly_step(3, None).unwrap();
    assert_eq!(first, (2, true, 3));
    let second = assembly_step(3, Some(first.0)).unwrap();
    assert_eq!(second, (1, true, 2));
    let last = assembly_step(3, Some(second.0)).unwrap();
    assert_eq!(last, (0, false, 1));
    assert_eq!(assembly_step(3, Some(last.0)), None);
    assert_eq!(assembly_step(1, None), Some((0, false, 1)));
    for quantity in [i64::from(i32::MAX) + 1, 1_i64 << 32, (1_i64 << 53) + 1, i64::MAX] {
        assert_eq!(assembly_step(quantity, None), Some((quantity - 1, true, quantity)));
        assert!(matches!(assembly_source_change(quantity, quantity - 1).as_slice(), [(IX_STACK_SIZE, Value::Int(old))] if *old == quantity));
    }
}

#[test]
fn repeated_assembly_source_change_uses_original_quantity_and_final_state() {
    let mut remaining = None;
    for _ in 0..2 {
        remaining = Some(assembly_step(3, remaining).unwrap().0);
    }
    let partial = assembly_source_change(3, remaining.unwrap());
    assert!(matches!(partial.as_slice(), [(IX_STACK_SIZE, Value::Int(3))]));

    remaining = Some(assembly_step(3, remaining).unwrap().0);
    let converted = assembly_source_change(3, remaining.unwrap());
    assert!(matches!(converted.as_slice(), [(IX_STACK_SIZE, Value::Int(3)), (IX_SINGLETON, Value::Bool(false))]));
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run this exact test in its own process"]
async fn real_assembly_split_repack_and_reassembly_change_lifetime() {
    use infinity_core::consts::{CATEGORY_SHIP, FLAG_HANGAR, GROUP_STRATEGIC_CRUISER, TYPE_CAPSULE};
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = crate::tests::shared_sde(&db).await;
    let fixture = crate::services::tests::fixture::create(&db).await.unwrap();
    let result = crate::tests::catch_scenario(async {
    let (mut client, _peer) = crate::services::tests::client_with_sde(db.clone(), fixture.character, sde.clone()).await;
    let station = sde.map.stations().next().unwrap().station_id;
    client.session.apply(vec![("stationid", Value::Int(station))]);
    db.execute("UPDATE game.characters SET station_id=$2 WHERE character_id=$1", &[&fixture.character, &station]).await.unwrap();
    let kind = sde.types.iter().find(|t| t.published == Some(true) && t.category_id == Some(CATEGORY_SHIP)
        && t.type_id != TYPE_CAPSULE && t.group_id.map(i64::from) != Some(GROUP_STRATEGIC_CRUISER)).unwrap().type_id;
    let stack = infinity_storage::dao::items::transfers::insert(&db, kind, fixture.character, station, FLAG_HANGAR, 2).await.unwrap();
    let split = super::assemble_ships(&mut client, vec![stack], None).await.unwrap()[0];
    let original = super::assemble_ships(&mut client, vec![stack], None).await.unwrap()[0];
    assert_ne!(split, stack); assert_eq!(original, stack);
    let split_life = infinity_storage::dao::items::ship_appearance::load(&db, split).await.unwrap().unwrap().assembly.unwrap();
    let old_life = infinity_storage::dao::items::ship_appearance::load(&db, original).await.unwrap().unwrap().assembly.unwrap();
    assert_ne!(split_life, old_life);
    assert!(super::assemble_ships(&mut client, vec![original], None).await.unwrap().is_empty());
    assert_eq!(infinity_storage::dao::items::ship_appearance::load(&db, original).await.unwrap().unwrap().assembly, Some(old_life));
    crate::services::ship::appearance::gm::change(&db, &client.world, &sde, infinity_core::consts::GM_ROLES,
        crate::services::ship::appearance::gm::Target::Item(original), crate::services::ship::appearance::gm::Change::Kills(5)).await.unwrap();
    let args = [Value::Dict(vec![(Value::Int(station), Value::list([Value::tuple([Value::Int(original), Value::Int(station)])]))])];
    let kwargs = Value::Dict(vec![(Value::str("destroyable"), Value::Bool(true))]);
    let call = infinity_service::call::Call { request: None, service: "repackagingSvc", method: "RepackageItems", args: &args, kwargs: &kwargs, bound: false, bind_params: None };
    crate::services::fitting::dispatch(&mut client, &call).await.unwrap().unwrap();
    let row = db.query_one("SELECT ship_assembly_id FROM game.items WHERE item_id=$1", &[&original]).await.unwrap();
    assert!(row.get::<_, Option<i64>>("ship_assembly_id").is_none());
    assert!(db.query_opt("SELECT 1 FROM game.ship_kill_counts WHERE ship_item_id=$1", &[&original]).await.unwrap().is_none());
    assert_eq!(super::assemble_ships(&mut client, vec![original], None).await.unwrap(), vec![original]);
    let fresh = infinity_storage::dao::items::ship_appearance::load(&db, original).await.unwrap().unwrap();
    assert_ne!(fresh.assembly.unwrap(), old_life); assert_eq!(fresh.player_kills, 0);
    }).await;
    crate::services::tests::fixture::cleanup(&db, fixture).await.unwrap();
    if let Err(panic) = result { std::panic::resume_unwind(panic); }
}
