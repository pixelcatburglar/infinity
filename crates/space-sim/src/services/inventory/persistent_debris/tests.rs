//! A live debris position and partial take survive cold restoration with the
//! original deadline; expiry removes only the remaining closure and later deposits.
use infinity_core::time::{filetime_now};
use super::*;
use infinity_core::consts::{CATEGORY_CHARGE, FLAG_CARGO, GROUP_FRIGATE, GROUP_WRECK};
use infinity_storage::dao::items::{creation, loading::{load_items, ItemQuery}, transfers};
use crate::scheduler;

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with real SDE; run serially"]
async fn expired_cold_root_destroys_remaining_and_later_deposits() {
    crate::tests::init_config();
    let db = Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = Arc::new(crate::sde::load(&db).await.unwrap());
    let wreck_type = sde.types.iter().find(|ty| ty.group_id == Some(GROUP_WRECK)).unwrap().type_id;
    let cargo_type = sde.types.iter().find(|ty| ty.published == Some(true) && ty.category_id == Some(CATEGORY_CHARGE)
        && ty.volume.is_some_and(|volume| volume > 0.0 && volume < 1.0)).unwrap().type_id;
    let hull = sde.types.iter().find(|ty| ty.published == Some(true) && ty.group_id == Some(GROUP_FRIGATE)
        && ty.fit_attribute(infinity_core::consts::dogma::ATTR_CAPACITY).is_some_and(|capacity| capacity >= 100.0)).unwrap().type_id;
    let fixture = crate::services::tests::fixture::create(&db).await.unwrap();
    let owner = fixture.character;
    let system = infinity_storage::dao::characters::ship::current(&db, owner).await.unwrap().unwrap().system.unwrap();
    let position = [1.0e16, 0.0, 0.0];
    let ship_position = [position[0] + 1000.0, 0.0, 0.0];
    let ship = creation::positioned(&db, hull, owner, system, ship_position).await.unwrap();
    infinity_storage::dao::characters::selection::set_ship(&db, owner, ship).await.unwrap();
    let world = World::new(db.clone(), sde.clone(), 1);
    world.system(system).await.unwrap();
    let row = infinity_storage::dao::items::space_ships::FreeShip { item_id: ship, type_id: hull, owner_id: owner,
        corporation_id: 1, alliance_id: -1, pos: ship_position };
    let prepared = crate::services::ship::balls::piloted(&db, sde.clone(), &row, owner, 0.0).await.unwrap();
    world.with(system, move |s| { s.take(ship); prepared.install(s, |s, ball| s.add_ship(ball)); }).await.unwrap();
    let root = creation::positioned(&db, wreck_type, owner, system, position).await.unwrap();
    let original = transfers::insert(&db, cargo_type, owner, root, FLAG_CARGO, 3).await.unwrap();
    let later = transfers::insert(&db, cargo_type, owner, ship, FLAG_CARGO, 2).await.unwrap();
    let created = filetime_now();
    let deadline = created + infinity_core::time::filetime_ticks_from_seconds(60);
    infinity_storage::dao::items::persistent_debris::insert(&db, &infinity_storage::dao::items::persistent_debris::DebrisMeta {
        root, source_ship_id: root, killmail_id: None, kind: infinity_storage::dao::items::persistent_debris::DebrisKind::Wreck,
        created_at: deadline - infinity_core::time::filetime_ticks_from_seconds(7200), expires_at: deadline,
    }).await.unwrap();
    infinity_storage::dao::items::loot_rights::insert(&db, root, &infinity_storage::dao::items::loot_rights::LootRights {
        owner, corporation: None, fleet: None, abandoned: false,
    }).await.unwrap();
    let expiry = job(root, deadline);
    scheduler::schedule(&db, &expiry).await.unwrap();
    let mut worlds = vec![world.clone()];
    let result = crate::tests::catch_scenario(async {
        world.publish_persistent_debris(root).await.unwrap();
        let moved_position = [position[0] + 100.0, 0.0, 0.0];
        let (sent, received) = tokio::sync::oneshot::channel();
        world.with(system, move |s| s.set_ball_position(root, moved_position, move |_, _| {
            sent.send(()).unwrap();
            true
        })).await.unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(5), received).await.unwrap().unwrap();
        assert_eq!(world.ball(system, root).await.unwrap().pos, moved_position);
        world.flush_positions().await.unwrap();
        assert_eq!(infinity_storage::dao::items::loot_rights::root(&db, root).await.unwrap().unwrap().pos, moved_position);
        let identity = infinity_service::identity::Identity { char_id: owner, ship_id: Some(ship),
            corp_id: 1, station_id: None, system_id: Some(system) };
        let (sender, _receiver) = tokio::sync::mpsc::unbounded_channel();
        let taken = crate::services::inventory::movement::move_item(&identity, &db, &world, &sde, Some(system),
            sender.clone(), &crate::services::inventory::access::Container::Item(ship),
            original, Some(root), Some(FLAG_CARGO), Some(1)).await.unwrap().unwrap();
        assert_ne!(taken, original);
        let take = load_items(&db, ItemQuery::Id(taken)).await.unwrap().pop().unwrap();
        assert_eq!((take.owner_id, take.location_id, take.quantity), (owner, ship, 1));
        let remainder = load_items(&db, ItemQuery::Id(original)).await.unwrap().pop().unwrap();
        assert_eq!((remainder.location_id, remainder.quantity), (root, 2));
        let batch_a = transfers::insert(&db, cargo_type, owner, root, FLAG_CARGO, 1).await.unwrap();
        let batch_b = transfers::insert(&db, cargo_type, owner, root, FLAG_CARGO, 2).await.unwrap();
        crate::services::inventory::movement::batch::move_items(&identity, &db, &world, &sde, Some(system),
            sender.clone(), &crate::services::inventory::access::Container::Item(ship),
            vec![batch_a, batch_b], Some(root), Some(FLAG_CARGO)).await.unwrap();
        let moved = load_items(&db, ItemQuery::Ids(&[batch_a, batch_b])).await.unwrap();
        assert_eq!(moved.len(), 2);
        assert!(moved.iter().all(|item| item.location_id == ship && item.owner_id == owner));
        assert_eq!(moved.iter().map(|item| item.quantity).sum::<i64>(), 3);
        world.remove_ball(system, root).await;
        world.remove_ball(system, ship).await;
        let restored = World::new(db.clone(), sde.clone(), 1);
        worlds.push(restored.clone());
        assert!(restored.with(system, |_| ()).await.is_none());
        restored.system(system).await.unwrap();
        let restored_contents = load_items(&db, ItemQuery::Location(root)).await.unwrap();
        assert_eq!(restored_contents.iter().map(|item| (item.item_id, item.quantity)).collect::<Vec<_>>(), [(original, 2)]);
        assert_eq!(restored.ball(system, root).await.unwrap().pos, moved_position);
        let meta = infinity_storage::dao::items::persistent_debris::get(&db, root).await.unwrap().unwrap();
        assert_eq!((meta.created_at, meta.expires_at), (deadline - infinity_core::time::filetime_ticks_from_seconds(7200), deadline));
        assert!(filetime_now() < deadline, "cold restoration must complete before the original deadline");
        let prepared = crate::services::ship::balls::piloted(&db, sde.clone(), &row, owner, 0.0).await.unwrap();
        restored.with(system, move |s| { s.take(ship); prepared.install(s, |s, ball| s.add_ship(ball)); }).await.unwrap();
        let deposited = crate::services::inventory::movement::move_item(&identity, &db, &restored, &sde, Some(system),
            sender, &crate::services::inventory::access::Container::Item(root),
            later, Some(ship), Some(FLAG_CARGO), None).await.unwrap().unwrap();
        let deposit = load_items(&db, ItemQuery::Id(deposited)).await.unwrap().pop().unwrap();
        assert_eq!((deposit.owner_id, deposit.location_id, deposit.quantity), (owner, root, 2));
        assert_eq!(infinity_storage::dao::items::persistent_debris::get(&db, root).await.unwrap().unwrap().expires_at, deadline);
        let remaining = deadline - filetime_now();
        assert!(remaining > 0, "all live operations must finish before expiry");
        let due = infinity_core::time::unix_ms_from_filetime_ceil(deadline);
        let (sent, received) = tokio::sync::oneshot::channel();
        restored.with(system, move |s| s.schedule_at(due, move |_| {
            let _ = sent.send(());
        })).await.unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(75), received).await.unwrap().unwrap();
        assert!(filetime_now() >= deadline);
        restored.remove_ball(system, root).await;
        restored.remove_ball(system, ship).await;
        let cold = World::new(db.clone(), sde.clone(), 1);
        worlds.push(cold.clone());
        assert!(cold.with(system, |_| ()).await.is_none());
        handle(db.clone(), cold.clone(), expiry).await.unwrap();
        assert!(cold.with(system, |_| ()).await.is_none(), "expiry must not load a cold system");
        for id in [root, original, later, deposited] {
            assert!(load_items(&db, ItemQuery::Id(id)).await.unwrap().is_empty());
        }
        assert!(infinity_storage::dao::items::persistent_debris::get(&db, root).await.unwrap().is_none());
        assert!(infinity_storage::dao::items::loot_rights::get(&db, root).await.unwrap().is_none());
        let take = load_items(&db, ItemQuery::Id(taken)).await.unwrap().pop().unwrap();
        assert_eq!((take.owner_id, take.location_id, take.quantity), (owner, ship, 1));
        cold.system(system).await.unwrap();
        assert!(cold.ball(system, root).await.is_none());
    }).await;
    for world in worlds {
        world.remove_ball(system, root).await;
        world.remove_ball(system, ship).await;
    }
    scheduler::cancel(&db, &job_id(root)).await.unwrap();
    crate::services::tests::fixture::cleanup(&db, fixture).await.unwrap();
    if let Err(panic) = result { std::panic::resume_unwind(panic); }
}
