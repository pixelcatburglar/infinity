//! Real ordinary Scoop RPC, foreign public pickup, cold roots and expiry.
use super::*;
use marshal::Value;
use infinity_core::consts::{CATEGORY_SHIP, TYPE_CORPSE, GROUP_SOLAR_SYSTEM, dogma::{ATTR_CAPACITY, ATTR_FLEET_HANGAR_CAPACITY}};
use {infinity_storage::dao::items::{creation, inventory, loading, space_ships::FreeShip}, crate::services::tests::{client, fixture}};

async fn rpc(c: &mut crate::client::Client, system: i64, root: i64, method: &str) -> Result<(), CallError> {
    let bind = Value::tuple([Value::Int(system), Value::Int(i64::from(GROUP_SOLAR_SYSTEM))]);
    let args = [Value::Int(root)];
    super::super::dispatch(c, &infinity_service::call::Call { request: None, service: "ship", method, args: &args,
        kwargs: &Value::None, bound: true, bind_params: Some(&bind) }).await.unwrap().map(|_| ())
}

async fn install(c: &mut crate::client::Client, system: i64, ship: i64, kind: i32, position: [f64; 3]) {
    let pilot = c.session.int("charid").unwrap();
    let row = FreeShip { item_id: ship, type_id: kind, owner_id: pilot, corporation_id: 1, alliance_id: -1, pos: position };
    let prepared = super::super::balls::piloted(&c.db, c.sde.clone(), &row, pilot, 0.0).await.unwrap();
    c.world.with(system, move |s| { s.take(ship); prepared.install(s, |s, ball| s.add_ship(ball)); }).await.unwrap();
    c.world.register_pilot(pilot, c.notify_tx.clone());
    c.session.apply(vec![("shipid", Value::Int(ship)), ("corpid", Value::Int(1)),
        ("stationid", Value::None), ("solarsystemid", Value::Int(system)), ("solarsystemid2", Value::Int(system))]);
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run serially"]
async fn public_corpse_rpc_cold_capacity_race_and_expiry() {
    crate::tests::init_config();
    let db = Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let victim = fixture::create(&db).await.unwrap();
    let collectors = [fixture::create(&db).await.unwrap(), fixture::create(&db).await.unwrap()];
    let mut roots = Vec::new();
    let mut ships = Vec::new();
    let mut worlds = Vec::new();
    let result = crate::tests::catch_scenario(async {
        let (mut first, _peer1) = client(db.clone(), collectors[0].character).await;
        let (mut second, _peer2) = client(db.clone(), collectors[1].character).await;
        first.login.user_id = collectors[0].account;
        second.login.user_id = collectors[1].account;
        let sde = first.sde.clone();
        let system = sde.map.systems().next().unwrap().solar_system_id;
        let kind = sde.types.iter().find(|ty| ty.category_id == Some(CATEGORY_SHIP)
            && ty.fit_attribute(ATTR_FLEET_HANGAR_CAPACITY).is_some_and(|room| room > 100.0)
            && ty.fit_attribute(ATTR_CAPACITY).is_some_and(|room| room > 100.0)).unwrap().type_id;
        let position = [1.0e16, 0.0, 0.0];
        let ship_radius = f64::from(super::super::balls::radius(&sde, kind).unwrap());
        let corpse_radius = f64::from(sde.types.get(TYPE_CORPSE).unwrap().radius
            .unwrap_or(f64::from(crate::services::combat::groups_health::wreck::DEBRIS_DEFAULT_RADIUS)) as f32);
        let offset = ship_radius + corpse_radius + super::super::DOCKING_RANGE / 2.0;
        let collector_positions = [
            [position[0], position[1] + offset, position[2]],
            [position[0], position[1] - offset, position[2]],
        ];
        for (collector, collector_position) in collectors.into_iter().zip(collector_positions) {
            let ship = creation::positioned(&db, kind, collector.character, system, collector_position).await.unwrap();
            ships.push(ship);
            db.execute("UPDATE game.characters SET station_id=NULL,solar_system_id=$2,ship_id=$3 WHERE character_id=$1",
                &[&collector.character, &system, &ship]).await.unwrap();
        }
        let root = creation::positioned(&db, TYPE_CORPSE, victim.character, system, position).await.unwrap();
        roots.push(root);
        let name = "\u{9057}\u{4f53}\u{6d4b}\u{8bd5}\u{03be}";
        assert!(inventory::rename(&db, root, name, victim.character, TYPE_CORPSE, system, 0, i32::MAX).await.unwrap());
        let created = infinity_core::time::filetime_now();
        let deadline = created + infinity_core::time::filetime_ticks_from_seconds(7200);
        persistent_debris::insert(&db, &persistent_debris::DebrisMeta { root, source_ship_id: root,
            killmail_id: None, kind: DebrisKind::Corpse, created_at: created, expires_at: deadline }).await.unwrap();
        let expiry = crate::services::inventory::persistent_debris::job(root, deadline);
        crate::scheduler::schedule(&db, &expiry).await.unwrap();
        let world = World::new(db.clone(), sde.clone(), 0);
        worlds.push((world.clone(), system));
        world.system(system).await.unwrap();
        assert_eq!(world.ball(system, root).await.unwrap().pos, position);
        let generation = world.with(system, move |s| s.persistent_generation(root)).await.flatten().unwrap();
        world.publish_persistent_debris(root).await.unwrap();
        assert_eq!(world.with(system, move |s| s.persistent_generation(root)).await.flatten(), Some(generation));
        world.remove_ball(system, root).await;
        for ship in &ships { world.remove_ball(system, *ship).await; }
        let cold = World::new(db.clone(), sde.clone(), 0);
        worlds.push((cold.clone(), system));
        cold.system(system).await.unwrap();
        assert_eq!(cold.ball(system, root).await.unwrap().slim.iter().find(|(key, _)| *key == "name").map(|(_, value)| value), Some(&Value::unicode(name)));
        first.world = cold.clone(); second.world = cold.clone();
        install(&mut first, system, ships[0], kind, collector_positions[0]).await;
        install(&mut second, system, ships[1], kind, collector_positions[1]).await;
        assert!(infinity_storage::dao::items::dogma::set_override(&db, ships[0], ATTR_CAPACITY, 0.0).await.unwrap());
        assert!(rpc(&mut first, system, root, "Scoop").await.is_err(), "full cargo must retain the root");
        infinity_storage::dao::items::dogma::clear_override(&db, ships[0], ATTR_CAPACITY).await.unwrap();
        assert!(super::super::transition_fixture::place_stopped(&cold, system, ships[0], [position[0] + 1.0e6, 0.0, 0.0]).await);
        assert!(rpc(&mut first, system, root, "Scoop").await.is_err(), "range is sampled from the actor");
        assert!(super::super::transition_fixture::place_stopped(&cold, system, ships[0], collector_positions[0]).await);
        first.session.apply(vec![("stationid", Value::Int(1))]);
        assert!(rpc(&mut first, system, root, "Scoop").await.is_err(), "docked stale session cannot scoop");
        first.session.apply(vec![("stationid", Value::None)]);
        cold.remove_ball(system, root).await;
        assert!(rpc(&mut first, system, root, "Scoop").await.is_err(), "absent actor source cannot scoop");
        cold.publish_persistent_debris(root).await.unwrap();
        let (first_tx, mut first_notices) = tokio::sync::mpsc::unbounded_channel();
        let (second_tx, mut second_notices) = tokio::sync::mpsc::unbounded_channel();
        cold.register_pilot(collectors[0].character, first_tx);
        cold.register_pilot(collectors[1].character, second_tx);
        let (a, b) = tokio::join!(rpc(&mut first, system, root, "Scoop"), rpc(&mut second, system, root, "Scoop"));
        assert_ne!(a.is_ok(), b.is_ok(), "exactly one collector takes the same item: a={a:?}, b={b:?}");
        let winner = usize::from(b.is_ok());
        let item = loading::load_items(&db, ItemQuery::Id(root)).await.unwrap().pop().unwrap();
        assert_eq!((item.owner_id, item.location_id, item.flag_id, item.type_id), (collectors[winner].character, ships[winner], FLAG_CARGO, TYPE_CORPSE));
        let visible = infinity_service::items::enrich_item(&sde, item).unwrap();
        let expected = vec![infinity_service::items::item_row(&visible),
            infinity_service::items::item_change_dict([(infinity_core::consts::IX_LOCATION_ID, Value::Int(system)),
                (infinity_core::consts::IX_FLAG, Value::Int(0)),
                (infinity_core::consts::IX_OWNER_ID, Value::Int(victim.character))]), Value::None];
        let (delivered, other) = if winner == 0 { (&mut first_notices, &mut second_notices) } else { (&mut second_notices, &mut first_notices) };
        assert!(std::iter::from_fn(|| delivered.try_recv().ok()).any(|(event, args)| event == "OnItemChange" && args == expected),
            "the collector must receive the original corpse movement and ownership payload");
        assert!(!std::iter::from_fn(|| other.try_recv().ok()).any(|(event, args)| event == "OnItemChange" && args == expected));
        assert_eq!(infinity_storage::dao::characters::social::locations(&db, &[root]).await.unwrap().pop().unwrap().name.as_deref(), Some(name));
        assert!(persistent_debris::get(&db, root).await.unwrap().is_none());
        assert!(db.query_opt("SELECT job_id FROM game.jobs WHERE job_id=$1", &[&expiry.id]).await.unwrap().is_none());
        assert!(cold.ball(system, root).await.is_none());
        assert!(cold.with(system, move |s| s.persistent_generation(root)).await.flatten().is_none());
        crate::services::inventory::persistent_debris::handle(db.clone(), cold.clone(), expiry).await.unwrap();
        assert!(!loading::load_items(&db, ItemQuery::Id(root)).await.unwrap().is_empty());
        cold.converge_loss_debris(root).await.unwrap();
        assert!(cold.ball(system, root).await.is_none(), "loss history cannot resurrect a scooped root");
        assert!(rpc(&mut second, system, root, "ScoopToFleetHangar").await.is_err(), "an already taken root cannot move again");
        let moved = crate::db::outbox::tests::events(&db, "ItemsMoved", collectors[winner].character).await;
        assert_eq!(moved.iter().filter(|event| matches!(event,
            crate::lua::events::GameEvent::ItemsMoved { char_id, item_id, from_location_id, to_location_id, quantity }
                if *char_id == collectors[winner].character && *item_id == root && *from_location_id == system
                    && *to_location_id == ships[winner] && *quantity == 1)).count(), 1);
        let fleet_root = creation::positioned(&db, TYPE_CORPSE, victim.character, system, position).await.unwrap();
        roots.push(fleet_root);
        assert!(inventory::rename(&db, fleet_root, name, victim.character, TYPE_CORPSE, system, 0, i32::MAX).await.unwrap());
        persistent_debris::insert(&db, &persistent_debris::DebrisMeta { root: fleet_root, source_ship_id: fleet_root,
            killmail_id: None, kind: DebrisKind::Corpse, created_at: created, expires_at: deadline }).await.unwrap();
        cold.publish_persistent_debris(fleet_root).await.unwrap();
        rpc(&mut second, system, fleet_root, "ScoopToFleetHangar").await.unwrap();
        let fleet_item = loading::load_items(&db, ItemQuery::Id(fleet_root)).await.unwrap().pop().unwrap();
        assert_eq!((fleet_item.location_id, fleet_item.flag_id, fleet_item.type_id), (ships[1], FLAG_FLEET_HANGAR, TYPE_CORPSE));
        assert_eq!(infinity_storage::dao::characters::social::locations(&db, &[fleet_root]).await.unwrap().pop().unwrap().name.as_deref(), Some(name));

        let remaining = creation::positioned(&db, TYPE_CORPSE, victim.character, system, position).await.unwrap();
        roots.push(remaining);
        persistent_debris::insert(&db, &persistent_debris::DebrisMeta { root: remaining, source_ship_id: remaining,
            killmail_id: None, kind: DebrisKind::Corpse, created_at: created, expires_at: deadline }).await.unwrap();
        cold.publish_persistent_debris(remaining).await.unwrap();
        let due = infinity_core::time::filetime_now() - 1;
        db.execute("UPDATE game.persistent_debris SET expires_at=$2 WHERE root_item_id=$1", &[&remaining, &due]).await.unwrap();
        crate::services::inventory::persistent_debris::handle(db.clone(), cold.clone(), crate::services::inventory::persistent_debris::job(remaining, due)).await.unwrap();
        assert!(cold.ball(system, remaining).await.is_none());
        assert!(loading::load_items(&db, ItemQuery::Id(remaining)).await.unwrap().is_empty());
        let restart = World::new(db.clone(), sde, 0);
        worlds.push((restart.clone(), system));
        restart.system(system).await.unwrap();
        assert!(restart.ball(system, root).await.is_none());
        assert!(restart.ball(system, remaining).await.is_none());
    }).await;
    for (world, system) in worlds {
        for id in roots.iter().chain(&ships) { world.remove_ball(system, *id).await; }
    }
    for root in roots { crate::scheduler::cancel(&db, &crate::services::inventory::persistent_debris::job_id(root)).await.unwrap(); }
    for collector in collectors { fixture::cleanup(&db, collector).await.unwrap(); }
    fixture::cleanup(&db, victim).await.unwrap();
    if let Err(panic) = result { std::panic::resume_unwind(panic); }
}
