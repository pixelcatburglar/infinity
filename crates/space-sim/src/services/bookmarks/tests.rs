//! Shared bookmark wire and authorization regressions.
use infinity_core::time::{filetime_now};
mod permissions;
mod notifications;

use super::context;
use infinity_storage::dao::bookmarks as dao;
use infinity_social::bookmarks::{mutations, navigation};
use marshal::Value;
use crate::{client::Client, db::Db}; use infinity_service::call::{Call, CallError};
use crate::services::tests::fixture;

async fn rpc(c: &mut Client, service: &str, method: &str, args: &[Value]) -> Result<Value, CallError> {
    let kwargs = Value::Dict(vec![]);
    crate::services::dispatch(c, &Call { request: None, service, method, args, kwargs: &kwargs, bound: false, bind_params: None }).await
}
async fn group(c: &mut Client, name: &str) -> i64 {
    rpc(c, "ownerGroupManager", "Create", &[Value::unicode(name), Value::unicode("")]).await.unwrap().as_int().unwrap()
}
async fn grant(c: &mut Client, group: i64, member: i64) {
    let rows = Value::Dict(vec![(Value::Int(member), Value::Int(0))]);
    assert_eq!(rpc(c, "ownerGroupManager", "AddMembers", &[Value::Int(group), rows]).await.unwrap(), Value::list([]));
}
async fn folder(c: &mut Client, groups: [Option<i64>; 4]) -> i64 {
    let mut args = vec![Value::Bool(false), Value::unicode("shared"), Value::unicode("description")];
    args.extend(groups.into_iter().map(|id| id.map(Value::Int).unwrap_or(Value::None)));
    let row = rpc(c, "accessGroupBookmarkMgr", "AddFolder", &args).await.unwrap();
    infinity_service::values::value_field(&row, "folderID").unwrap().as_int().unwrap()
}
fn ids(ids: &[i64]) -> Value { Value::list(ids.iter().copied().map(Value::Int)) }
async fn cleanup(db: &Db, chars: &[i64]) {
    db.execute("DELETE FROM game.bookmarks WHERE folder_id IN (SELECT folder_id FROM game.bookmark_folders WHERE owner_id = ANY($1))", &[&chars]).await.unwrap();
    db.execute("DELETE FROM game.bookmark_subfolders WHERE folder_id IN (SELECT folder_id FROM game.bookmark_folders WHERE owner_id = ANY($1))", &[&chars]).await.unwrap();
    db.execute("DELETE FROM game.bookmark_folders WHERE owner_id = ANY($1)", &[&chars]).await.unwrap();
    db.execute("DELETE FROM game.access_group_logs WHERE character_id = ANY($1)", &[&chars]).await.unwrap();
    db.execute("DELETE FROM game.access_groups WHERE creator_id = ANY($1)", &[&chars]).await.unwrap();
}


#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL and external flock"]
async fn navigation_resolves_only_authorized_valid_bookmarks() {
    crate::tests::init_config();
    let db = Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let owner = fixture::create(&db).await.unwrap();
    let guest = fixture::create(&db).await.unwrap();
    let test_db = db.clone();
    let result = tokio::spawn(async move {
        let (mut a, _) = crate::services::tests::client(test_db.clone(), owner.character).await;
        let (b, _) = crate::services::tests::client(test_db.clone(), guest.character).await;
        let system = a.sde.map.all_celestials().find_map(|body| body.solar_system_id).unwrap();
        let admin = group(&mut a, "admin").await;
        let manage = group(&mut a, "manage").await;
        let use_group = group(&mut a, "use").await;
        let view = group(&mut a, "view").await;
        let shared = folder(&mut a, [Some(admin), Some(manage), Some(use_group), Some(view)]).await;
        let id = mutations::add(&context(&a), owner.character, shared, None, None, None, system, [1.0, 2.0, 3.0], "place", "", None).await.unwrap().items().unwrap()[0].as_int().unwrap();
        assert!(navigation::resolve_for_use(&b.db, &b.sde, b.session.int("charid"), id).await.is_err());
        grant(&mut a, view, guest.character).await;
        assert!(navigation::resolve_for_use(&b.db, &b.sde, b.session.int("charid"), id).await.is_err());
        for group in [use_group, manage, admin] {
            grant(&mut a, group, guest.character).await;
            let destination = navigation::resolve_for_use(&b.db, &b.sde, b.session.int("charid"), id).await.unwrap();
            assert_eq!((destination.system, destination.pos, destination.bookmark_id), (system, [1.0, 2.0, 3.0], id));
        }
        assert!(navigation::resolve_for_use(&b.db, &b.sde, b.session.int("charid"), i64::MAX).await.is_err());
        let args = [Value::Bool(true), Value::unicode("personal"), Value::unicode(""), Value::None, Value::None, Value::None, Value::None];
        let row = rpc(&mut a, "accessGroupBookmarkMgr", "AddFolder", &args).await.unwrap();
        let personal = infinity_service::values::value_field(&row, "folderID").unwrap().as_int().unwrap();
        let own = mutations::add(&context(&a), owner.character, personal, None, None, None, system, [4.0, 5.0, 6.0], "own", "", None).await.unwrap().items().unwrap()[0].as_int().unwrap();
        assert!(navigation::resolve_for_use(&a.db, &a.sde, a.session.int("charid"), own).await.is_ok());
        assert!(navigation::resolve_for_use(&b.db, &b.sde, b.session.int("charid"), own).await.is_err());
        test_db.execute("UPDATE game.bookmarks SET expiry = $2 WHERE bookmark_id = $1", &[&own, &filetime_now()]).await.unwrap();
        assert!(navigation::resolve_for_use(&a.db, &a.sde, a.session.int("charid"), own).await.is_err());
        test_db.execute("UPDATE game.bookmarks SET expiry = NULL, x = $2 WHERE bookmark_id = $1", &[&own, &f64::NAN]).await.unwrap();
        assert!(navigation::resolve_for_use(&a.db, &a.sde, a.session.int("charid"), own).await.is_err());
        test_db.execute("UPDATE game.bookmarks SET x = 0, location_id = 0 WHERE bookmark_id = $1", &[&own]).await.unwrap();
        assert!(navigation::resolve_for_use(&a.db, &a.sde, a.session.int("charid"), own).await.is_err());
    }).await;
    cleanup(&db, &[owner.character, guest.character]).await;
    for f in [owner, guest] { fixture::cleanup(&db, f).await.unwrap(); }
    result.unwrap();
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with imported SDE"]
async fn beyonce_bookmark_routes_create_once_and_validate_scan_results() {
    crate::tests::init_config();
    let db = Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let owner = fixture::create(&db).await.unwrap();
    let test_db = db.clone();
    let result = tokio::spawn(async move {
        let (mut client, _connection) = crate::services::tests::client(test_db.clone(), owner.character).await;
        let args = [Value::Bool(true), Value::unicode("personal"), Value::unicode(""), Value::None, Value::None, Value::None, Value::None];
        let row = rpc(&mut client, "accessGroupBookmarkMgr", "AddFolder", &args).await.unwrap();
        let folder = infinity_service::values::value_field(&row, "folderID").unwrap().as_int().unwrap();
        let celestial = client.sde.map.all_celestials().find(|body| body.solar_system_id.is_some() && body.x.is_some() && body.y.is_some() && body.z.is_some()).unwrap();
        let system = celestial.solar_system_id.unwrap();
        let item = celestial.item_id;
        client.world.system(system).await.unwrap();
        client.session.apply(vec![("solarsystemid", Value::Int(system)), ("solarsystemid2", Value::Int(system))]);
        let result = rpc(&mut client, "beyonce", "BookmarkLocation", &[Value::Int(item), Value::Int(folder), Value::unicode("position"), Value::unicode(""), Value::None]).await.unwrap();
        let rows = dao::bookmarks(&test_db, &[folder], i64::MIN).await.unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(result.items().unwrap()[0].as_int(), Some(rows[0].bookmark_id));
        assert!(rpc(&mut client, "beyonce", "BookmarkScanResult", &[Value::Int(system), Value::unicode("missing"), Value::unicode(""), Value::str("missing"), Value::Int(folder), Value::None]).await.is_err());
        assert_eq!(dao::bookmarks(&test_db, &[folder], i64::MIN).await.unwrap().len(), 1);
    }).await;
    cleanup(&db, &[owner.character]).await;
    fixture::cleanup(&db, owner).await.unwrap();
    result.unwrap();
}
