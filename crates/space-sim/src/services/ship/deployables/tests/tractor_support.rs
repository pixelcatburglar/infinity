//! Shared legal placement and real root fixtures for deployable player flows.
use crate::services::drones::tests::fixture::Fixture;
use marshal::Value;

pub(super) async fn open() -> Fixture {
    let mut fixture = Fixture::real_system().await;
    crate::services::tests::fixture::park_clear_for_depot(&fixture.world, &fixture.sde, fixture.system, fixture.ship).await;
    fixture.client.session.apply(vec![("solarsystemid", Value::Int(fixture.system)), ("shipid", Value::Int(fixture.ship)), ("charid", Value::Int(fixture.owner))]);
    assert!(fixture.world.after(fixture.system, 1100).await);
    fixture
}

pub(super) async fn drop(fixture: &mut Fixture, type_id: i32) -> i64 {
    let (owner, ship) = (fixture.owner, fixture.ship);
    let item: i64 = fixture.db.query_one(
        "INSERT INTO game.items (type_id,owner_id,location_id,flag_id,quantity,singleton) VALUES ($1,$2,$3,$4,1,true) RETURNING item_id",
        &[&type_id, &owner, &ship, &infinity_core::consts::FLAG_CARGO]).await.unwrap().get("item_id");
    crate::services::tests::fixture::native_drop_item(&mut fixture.client, fixture.system, item).await
}

pub(super) async fn active(fixture: &Fixture, item: i64) {
    for _ in 0..30 {
        if fixture.world.with(fixture.system, move |s| s.deployable(item).is_some_and(|row| row.current.phase == "active")).await == Some(true) { return; }
        assert!(fixture.world.after(fixture.system, 1000).await);
    }
    panic!("automatic activation did not complete");
}

pub(super) async fn corpse(fixture: &Fixture, owner: i64, position: [f64; 3]) -> i64 {
    let root = infinity_storage::dao::items::creation::positioned(&fixture.db, infinity_core::consts::TYPE_CORPSE, owner, fixture.system, position).await.unwrap();
    let created_at = infinity_core::time::filetime_now();
    let expires_at = created_at + infinity_core::time::filetime_ticks_from_seconds(7200);
    infinity_storage::dao::items::persistent_debris::insert(&fixture.db, &infinity_storage::dao::items::persistent_debris::DebrisMeta {
        root, source_ship_id: root, killmail_id: None, kind: infinity_storage::dao::items::persistent_debris::DebrisKind::Corpse,
        created_at, expires_at,
    }).await.unwrap();
    crate::scheduler::schedule(&fixture.db, &crate::services::inventory::persistent_debris::job(root, expires_at)).await.unwrap();
    fixture.world.publish_persistent_debris(root).await.unwrap();
    root
}

pub(super) async fn npc(fixture: &Fixture, owner: i64, position: [f64; 3], loot: Vec<(i32, i64)>) -> i64 {
    let ty = fixture.sde.types.iter().find(|ty| ty.group_id == Some(infinity_core::consts::GROUP_WRECK)).unwrap();
    let (type_id, radius) = (ty.type_id, ty.radius.unwrap_or(100.0) as f32);
    // NPC victims do not stamp the pilots' shared fixture corporation onto loot.
    let corporation = fixture.sde.npc_corporations.iter().next().expect("SDE NPC corporation").corporation_id;
    for _ in 0..10 {
        let loot = loot.clone();
        if let Some(root) = fixture.world.with(fixture.system, move |s| s.npc_wreck_spawn(type_id, owner, corporation, position, radius, None, loot)).await.flatten() { return root; }
        assert!(fixture.world.after(fixture.system, 1000).await);
    }
    panic!("transient producer could not reserve root IDs");
}

pub(super) async fn inventory_call(fixture: &mut Fixture, item: i64, method: &str, args: &[Value]) -> infinity_service::call::CallResult {
    let bound = Value::tuple([Value::Int(item)]);
    let kwargs = Value::dict([("flag", Value::Int(i64::from(infinity_core::consts::FLAG_CARGO)))]);
    crate::services::dispatch(&mut fixture.client, &infinity_service::call::Call { request: None,
        service: crate::services::inventory::INVENTORY, method, args, kwargs: &kwargs, bound: true, bind_params: Some(&bound),
    }).await
}

pub(super) async fn contents(fixture: &Fixture, item: i64) -> Vec<infinity_storage::dao::items::loading::Item> {
    infinity_service::items::load_items(&fixture.db, &fixture.sde, infinity_storage::dao::items::loading::ItemQuery::Location(item)).await.unwrap()
}

pub(super) async fn take(fixture: &mut Fixture, root: i64, item: i64, quantity: i64) {
    let bound = Value::tuple([Value::Int(fixture.ship)]);
    let kwargs = Value::dict([("flag", Value::Int(i64::from(infinity_core::consts::FLAG_CARGO))), ("qty", Value::Int(quantity))]);
    crate::services::dispatch(&mut fixture.client, &infinity_service::call::Call { request: None,
        service: crate::services::inventory::INVENTORY, method: "Add", args: &[Value::Int(item), Value::Int(root)],
        kwargs: &kwargs, bound: true, bind_params: Some(&bound),
    }).await.unwrap();
}
