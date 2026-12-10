use infinity_core::consts::{FLAG_CARGO, FLAG_HANGAR, FLAG_HI_SLOT_FIRST, IX_LOCATION_ID};
use infinity_storage::dao::items::loading::Item;
use crate::db::outbox::{Effect, Notification, Outbox};
use super::MoveEffect;
use infinity_service::items::notify_item_removed;

mod container_capacity;

#[test]
fn broker_maps_only_typed_trash_refusal() {
    let refusal = infinity_service::call::user_error(infinity_core::messages::MSG_CANNOT_TRASH_ITEM, vec![]);
    assert_eq!(super::broker_refusal_key(&refusal), Some(infinity_core::messages::MSG_CANNOT_TRASH_ITEM));
    let unrelated = infinity_service::call::user_error(infinity_core::messages::MSG_CUSTOM_NOTIFY, vec![]);
    assert_eq!(super::broker_refusal_key(&unrelated), None);
}

#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL pointing to an initialized dedicated database"]
async fn missing_root_refuses_without_deleting_existing_items() {
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let fixture = crate::services::tests::fixture::create(&db).await.unwrap();
    let (mut client, _peer) = crate::services::tests::client(db.clone(), fixture.character).await;
    let (station_id, system) = {
        let station = client.sde.map.stations().next().expect("test SDE has a station");
        (station.station_id, station.solar_system_id.expect("test SDE station has a solar system"))
    };
    client.session.apply(vec![("stationid", marshal::Value::Int(station_id)), ("solarsystemid", marshal::Value::Int(system)), ("shipid", marshal::Value::Int(0))]);
    let ty = client.sde.types.iter().find(|ty| ty.category_id != Some(infinity_core::consts::CATEGORY_SHIP) && !client.sde.typelists.is_untrashable(ty.type_id, ty.group_id.unwrap_or_default(), ty.category_id.unwrap_or_default())).expect("test SDE has a trashable non-ship type");
    let item = infinity_storage::dao::items::transfers::insert(&db, ty.type_id, fixture.character, station_id, FLAG_HANGAR, 1).await.unwrap();
    let missing = item + 9_000_000_000;
    let result = super::trash_items(&mut client, &[missing], station_id).await;
    assert!(result.is_err());
    assert_eq!(db.query_one("SELECT count(*) AS n FROM game.items WHERE item_id=$1", &[&item]).await.unwrap().get::<_, i64>("n"), 1);
    crate::services::tests::fixture::cleanup(&db, fixture).await.unwrap();
}

#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL pointing to an initialized dedicated database"]
async fn broker_returns_catalogue_key_for_trash_business_refusal() {
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let fixture = crate::services::tests::fixture::create(&db).await.unwrap();
    let (mut client, _peer) = crate::services::tests::client(db.clone(), fixture.character).await;
    let station_id = client.sde.map.stations().next().expect("test SDE has a station").station_id;
    client.session.apply(vec![("stationid", marshal::Value::Int(station_id)), ("shipid", marshal::Value::Int(0))]);
    let args = vec![
        marshal::Value::List(vec![marshal::Value::Int(9_000_000_000)]),
        marshal::Value::Int(station_id),
    ];
    let call = infinity_service::call::Call { request: None,
        service: "invbroker",
        method: "TrashItems",
        args: &args,
        kwargs: &marshal::Value::None,
        bound: true,
        bind_params: None,
    };
    let result = crate::services::inventory::inv_broker::broker(&mut client, &call).await
        .expect("TrashItems must be handled")
        .expect("business refusal must be returned as a successful error-list result");
    assert!(matches!(result, marshal::Value::List(values)
        if values.len() == 1
            && values[0].as_text().is_some_and(|key| key == infinity_core::messages::MSG_CANNOT_TRASH_ITEM)));
    crate::services::tests::fixture::cleanup(&db, fixture).await.unwrap();
}

#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL pointing to an initialized dedicated database"]
async fn committed_trash_removes_descendants_and_notifies_for_each_item() {
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let fixture = crate::services::tests::fixture::create(&db).await.unwrap();
    let (mut client, _peer) = crate::services::tests::client(db.clone(), fixture.character).await;
    let station_id = client.sde.map.stations().next().expect("test SDE has a station").station_id;
    client.session.apply(vec![
        ("stationid", marshal::Value::Int(station_id)),
        ("shipid", marshal::Value::Int(0)),
    ]);
    let ty = client.sde.types.iter().find(|ty| {
        ty.category_id != Some(infinity_core::consts::CATEGORY_SHIP)
            && !client.sde.typelists.is_untrashable(
                ty.type_id,
                ty.group_id.unwrap_or_default(),
                ty.category_id.unwrap_or_default(),
            )
    }).expect("test SDE has a trashable non-ship type");
    let parent = infinity_storage::dao::items::transfers::insert(
        &db, ty.type_id, fixture.character, station_id, FLAG_HANGAR, 1,
    ).await.unwrap();
    let child: i64 = db.query_one(
        "INSERT INTO game.items (type_id, owner_id, location_id, flag_id, quantity, singleton) VALUES ($1, $2, $3, $4, 1, true) RETURNING item_id",
        &[&ty.type_id, &fixture.character, &parent, &FLAG_HANGAR],
    ).await.unwrap().get("item_id");
    let (notify_tx, mut notifications) = tokio::sync::mpsc::unbounded_channel();
    client.notify_tx = notify_tx;
    let expected = infinity_service::items::load_items(&db, &client.sde, infinity_storage::dao::items::loading::ItemQuery::Ids(&[parent, child])).await.unwrap();
    let expected_rows: Vec<_> = expected.into_iter().map(|item| {
        let gone = Item { location_id: infinity_core::consts::LOCATION_JUNKYARD, ..item };
        infinity_service::items::item_row(&gone)
    }).collect();
    assert_eq!(super::trash_items(&mut client, &[parent], station_id).await.unwrap(), marshal::Value::list([]));
    let received: Vec<_> = std::iter::from_fn(|| notifications.try_recv().ok()).collect();
    assert_eq!(received.len(), 2, "one OnItemChange per removed item");
    for row in expected_rows {
        assert!(received.iter().any(|(event, args)| event == "OnItemChange" && args.first() == Some(&row)));
    }
    assert_eq!(
        db.query_one("SELECT count(*) AS n FROM game.items WHERE item_id=ANY($1)", &[&vec![parent, child]]).await.unwrap().get::<_, i64>("n"),
        0,
    );
    crate::services::tests::fixture::cleanup(&db, fixture).await.unwrap();
}

#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL pointing to an initialized dedicated database"]
async fn refused_trash_rolls_back_parent_and_descendants_without_notifications() {
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let fixture = crate::services::tests::fixture::create(&db).await.unwrap();
    let (mut client, _peer) = crate::services::tests::client(db.clone(), fixture.character).await;
    let station_id = client.sde.map.stations().next().expect("test SDE has a station").station_id;
    client.session.apply(vec![
        ("stationid", marshal::Value::Int(station_id)),
        ("shipid", marshal::Value::Int(0)),
    ]);
    let ty = client.sde.types.iter().find(|ty| {
        ty.category_id != Some(infinity_core::consts::CATEGORY_SHIP)
            && !client.sde.typelists.is_untrashable(
                ty.type_id,
                ty.group_id.unwrap_or_default(),
                ty.category_id.unwrap_or_default(),
            )
    }).expect("test SDE has a trashable non-ship type");
    let parent = infinity_storage::dao::items::transfers::insert(
        &db, ty.type_id, fixture.character, station_id, FLAG_HANGAR, 1,
    ).await.unwrap();
    let child: i64 = db.query_one(
        "INSERT INTO game.items (type_id, owner_id, location_id, flag_id, quantity, singleton) VALUES ($1, $2, $3, $4, 1, true) RETURNING item_id",
        &[&ty.type_id, &fixture.character, &parent, &FLAG_HANGAR],
    ).await.unwrap().get("item_id");
    let (notify_tx, mut notifications) = tokio::sync::mpsc::unbounded_channel();
    client.notify_tx = notify_tx;

    assert!(super::trash_items(&mut client, &[parent, parent + 9_000_000_000], station_id).await.is_err());
    assert_eq!(
        db.query_one("SELECT count(*) AS n FROM game.items WHERE item_id=ANY($1)", &[&vec![parent, child]]).await.unwrap().get::<_, i64>("n"),
        2,
    );
    assert!(notifications.try_recv().is_err());
    crate::services::tests::fixture::cleanup(&db, fixture).await.unwrap();
}


#[test]
fn committed_trash_queues_old_location_removal_notification() {
    let item = Item {
        item_id: 42,
        type_id: 7,
        owner_id: 9,
        location_id: 60003760,
        flag_id: FLAG_HANGAR,
        quantity: 1,
        singleton: true,
        group_id: 1,
        category_id: 6,
        custom_info: None, binding_owner: None,
    };
    let mut outbox: Outbox<MoveEffect> = Outbox::default();
    notify_item_removed(&mut outbox, item);
    let entries = outbox.into_entries();
    assert_eq!(entries.len(), 1);
    let Effect::Notification(Notification::DirectClient { event, args }) = &entries[0] else {
        panic!("trash must queue a direct removal notification")
    };
    assert_eq!(event, "OnItemChange");
    assert!(matches!(&args[1], marshal::Value::Dict(fields) if fields.iter().any(|(key, value)| key.as_int() == Some(IX_LOCATION_ID) && value.as_int() == Some(60003760))));
}
type Rx = tokio::sync::mpsc::UnboundedReceiver<(String, Vec<marshal::Value>)>;
async fn roots_fixture() -> (crate::db::Db, crate::services::tests::fixture::Fixture, crate::client::Client, tokio::net::TcpStream, i64, i64, i64, i64) {
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let fixture = crate::services::tests::fixture::create(&db).await.unwrap();
    let (client, peer) = crate::services::tests::client(db.clone(), fixture.character).await;
    let (station, remote, system, remote_system) = { let mut stations = client.sde.map.stations().filter(|row| row.solar_system_id.is_some()); let (a, b) = (stations.next().unwrap(), stations.next().unwrap()); (a.station_id, b.station_id, a.solar_system_id.unwrap(), b.solar_system_id.unwrap()) };
    (db, fixture, client, peer, station, remote, system, remote_system)
}
fn types(sde: &infinity_sde::Sde) -> (i32, i32, i32, i32) { let pick = |category: i32| sde.types.iter().find(|ty| ty.category_id == Some(category) && !sde.typelists.is_untrashable(ty.type_id, ty.group_id.unwrap_or_default(), category)).unwrap().type_id;
    (pick(infinity_core::consts::CATEGORY_SHIP), pick(infinity_core::consts::CATEGORY_MODULE), sde.types.iter().find(|ty| infinity_service::items::custody::is_ordinary_container(sde, ty.type_id)).unwrap().type_id, sde.types.iter().find(|ty| ty.category_id != Some(infinity_core::consts::CATEGORY_SHIP) && ty.category_id != Some(infinity_core::consts::CATEGORY_MODULE) && !sde.typelists.is_untrashable(ty.type_id, ty.group_id.unwrap_or_default(), ty.category_id.unwrap_or_default())).unwrap().type_id) }
async fn item(db: &crate::db::Db, ty: i32, owner: i64, location: i64, flag: i32) -> i64 { infinity_storage::dao::items::transfers::insert(db, ty, owner, location, flag, 1).await.unwrap() }
async fn unit(db: &crate::db::Db, ty: i32, owner: i64, location: i64, flag: i32) -> i64 { infinity_storage::dao::items::creation::rookie_ship(db, ty, owner, location, flag).await.unwrap() }
fn session(c: &mut crate::client::Client, station: Option<i64>, system: i64) { c.session.apply(vec![("stationid", station.map_or(marshal::Value::None, marshal::Value::Int)), ("solarsystemid", marshal::Value::Int(system)), ("solarsystemid2", marshal::Value::Int(system)), ("shipid", marshal::Value::Int(station.map_or(1, |_| 0)))]); }
/// Real `invbroker` `TrashItems` dispatch: returns the wire result value.
async fn broker_trash(c: &mut crate::client::Client, ids: &[i64], outer: i64) -> marshal::Value {
    let args = [marshal::Value::List(ids.iter().map(|id| marshal::Value::Int(*id)).collect()), marshal::Value::Int(outer)];
    crate::services::inventory::inv_broker::broker(c, &infinity_service::call::Call { request: None, service: "invbroker", method: "TrashItems", args: &args, kwargs: &marshal::Value::None, bound: true, bind_params: None }).await.unwrap().unwrap()
}
fn cannot_trash(value: &marshal::Value) -> bool { matches!(value, marshal::Value::List(v) if v.len() == 1 && v[0].as_text().is_some_and(|key| key == infinity_core::messages::MSG_CANNOT_TRASH_ITEM)) }
/// Exact one-key refusal plus unchanged five-category state and silent channels.
async fn refuse(c: &mut crate::client::Client, db: &crate::db::Db, rx: &mut Rx, ids: &[i64], outer: i64, scope: &[i64]) {
    let before = crate::dao::tests::item_state(db, scope).await.unwrap();
    assert!(cannot_trash(&broker_trash(c, ids, outer).await), "expected one-key CannotTrashItem business refusal");
    assert_eq!(crate::dao::tests::item_state(db, scope).await.unwrap(), before, "refused trash changed item state");
    assert!(rx.try_recv().is_err() && c.outbox.is_empty(), "refused trash notified");
}
/// Exact empty result, one OnItemChange per deleted row, and fully removed state.
async fn trashed(c: &mut crate::client::Client, db: &crate::db::Db, rx: &mut Rx, ids: &[i64], outer: i64) {
    let all = infinity_storage::dao::items::inventory::descendants(db, ids).await.unwrap();
    let gone: Vec<_> = infinity_service::items::load_items(db, &c.sde, infinity_storage::dao::items::loading::ItemQuery::Ids(&all)).await.unwrap()
        .into_iter().map(|item| infinity_service::items::item_row(&Item { location_id: infinity_core::consts::LOCATION_JUNKYARD, ..item })).collect();
    assert_eq!(broker_trash(c, ids, outer).await, marshal::Value::list([]));
    let received: Vec<_> = std::iter::from_fn(|| rx.try_recv().ok()).filter(|(event, _)| event == "OnItemChange").collect();
    assert_eq!(received.len(), gone.len(), "one OnItemChange per deleted row");
    for row in &gone { assert!(received.iter().any(|(_, args)| args.first() == Some(row))); }
    assert_eq!(crate::dao::tests::item_state(db, &all).await.unwrap(), crate::dao::tests::item_state(db, &[]).await.unwrap(), "deleted closure left state");
}

#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL pointing to an initialized dedicated database"]
async fn space_can_contents_refuse_trash() {
    let (db, f, mut c, _peer, station, _, system, _) = roots_fixture().await;
    let (_, _, can, leaf_ty) = types(&c.sde);
    let me = f.character;
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel(); c.notify_tx = tx;
    session(&mut c, Some(station), system);
    let outer = unit(&db, can, me, system, 0).await;
    let leaf = item(&db, leaf_ty, me, outer, FLAG_HANGAR).await;
    refuse(&mut c, &db, &mut rx, &[leaf], system, &[outer, leaf]).await; // A1 real broker, true outer
    let inner = unit(&db, can, me, outer, FLAG_HANGAR).await; let nested = item(&db, leaf_ty, me, inner, FLAG_HANGAR).await;
    refuse(&mut c, &db, &mut rx, &[nested], system, &[inner, nested]).await; // A2 nested container
    let docked_leaf = item(&db, leaf_ty, me, station, FLAG_HANGAR).await;
    refuse(&mut c, &db, &mut rx, &[leaf], station, &[outer, leaf]).await; // A3 forged station outer
    refuse(&mut c, &db, &mut rx, &[docked_leaf, leaf], station, &[outer, leaf, docked_leaf]).await; // A3 atomic mixed batch
    crate::services::tests::fixture::cleanup(&db, f).await.unwrap();
}

#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL pointing to an initialized dedicated database"]
async fn remote_station_items_trash_by_terminal() {
    let (db, f, mut c, _peer, station, remote, system, remote_system) = roots_fixture().await;
    let (hull, module, _, leaf_ty) = types(&c.sde);
    let me = f.character;
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel(); c.notify_tx = tx;
    session(&mut c, Some(station), system); // B1 remote hangar stack, docked at A
    let stack = item(&db, leaf_ty, me, remote, FLAG_HANGAR).await;
    trashed(&mut c, &db, &mut rx, &[stack], remote).await;
    let floating = item(&db, leaf_ty, me, remote, FLAG_HANGAR).await;
    session(&mut c, None, system); // B1 same stack while in space
    trashed(&mut c, &db, &mut rx, &[floating], remote).await;
    let local = item(&db, leaf_ty, me, remote, FLAG_HANGAR).await;
    session(&mut c, Some(remote), remote_system); // B1 same-station control
    trashed(&mut c, &db, &mut rx, &[local], remote).await;
    for space in [false, true] { // B2 inactive remote hull with cargo and a fitted module
        let ship = unit(&db, hull, me, remote, FLAG_HANGAR).await;
        item(&db, leaf_ty, me, ship, FLAG_CARGO).await; unit(&db, module, me, ship, FLAG_HI_SLOT_FIRST).await;
        if space { session(&mut c, None, system); } else { session(&mut c, Some(station), system); }
        trashed(&mut c, &db, &mut rx, &[ship], remote).await;
    }
    let ship = unit(&db, hull, me, remote, FLAG_HANGAR).await; // B3 cargo child alone refuses
    let child = item(&db, leaf_ty, me, ship, FLAG_CARGO).await; let fitted = unit(&db, module, me, ship, FLAG_HI_SLOT_FIRST).await;
    session(&mut c, Some(station), system);
    refuse(&mut c, &db, &mut rx, &[child], remote, &[ship, child, fitted]).await;
    session(&mut c, Some(remote), remote_system); // B3 same-station child control
    trashed(&mut c, &db, &mut rx, &[child], remote).await;
    crate::services::tests::fixture::cleanup(&db, f).await.unwrap();
}
