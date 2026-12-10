//! Real Lua-owned `GetFightersForShip` dispatch regression.
use std::sync::Arc;

use marshal::Value;

use super::*;
use crate::lua::host::Resources;
use crate::lua::reload::Host;
use infinity_service::call::Call;

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE"]
async fn dispatched_snapshot_returns_own_empty_hull_tuple() {
    crate::tests::init_config();
    let db = Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = Arc::new(crate::sde::load(&db).await.unwrap());
    let world = crate::space::World::new(db.clone(), sde.clone(), 1);
    let hub = crate::chat::Hub::new("test", db.clone(), world.clone());
    let pilots = crate::lua::host::pilots::Pilots::new(&db, hub).await.unwrap();
    let root = std::env::temp_dir().join(format!("fighter-snapshot-{}", crate::handshake::random_u64()));
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("fighter_mgr.lua"), include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/lua/fighter_mgr.lua"))).unwrap();
    let config = infinity_config::lua::LuaConfig { scripts_dir: root.to_string_lossy().into_owned(), ..Default::default() };
    let resources = Resources { db: db.clone(), sde: sde.clone(), world, pilots, store_value_limit_bytes: 65536 };
    let catalogue = crate::lua::catalogue::Catalogue::load(&db, &config, &sde).await.unwrap();
    let host = Arc::new(Host::new(config, resources, catalogue).await.unwrap());
    let character = crate::services::tests::fixture::create(&db).await.unwrap();
    let result = async {
        let (mut client, _peer) = crate::services::tests::client(db.clone(), character.character).await;
        client.login.user_id = character.account;
        assert_eq!(client.session.int("charid"), Some(character.character));
        let empty = Value::Dict(vec![]);
        let call = Call { request: None, service: "fighterMgr", method: "GetFightersForShip", args: &[], kwargs: &empty, bound: false, bind_params: None };
        let snapshot = dispatch_host(&mut client, &call, &host).await.expect("fighter snapshot is claimed").unwrap();
        let Value::Tuple(parts) = snapshot else { panic!("fighter snapshot must be a tuple") };
        assert_eq!(parts.len(), 3);
        assert!(matches!(&parts[0], Value::List(rows) if rows.is_empty()));
        assert!(matches!(&parts[1], Value::List(rows) if rows.is_empty()));
        assert!(matches!(&parts[2], Value::Dict(states) if states.is_empty()));
    }.await;
    crate::services::tests::fixture::cleanup(&db, character).await.unwrap();
    result
}
