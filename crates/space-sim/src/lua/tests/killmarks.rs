//! Real required-package publication, reload and retained-pin regression.
use std::sync::Arc;
use crate::lua::{content::PinnedPolicy, host::Resources, reload::Host};

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run this exact test in its own process"]
async fn required_package_reload_retains_old_policy() {
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = Arc::new(crate::sde::load(&db).await.unwrap());
    let world = crate::space::World::new(db.clone(), sde.clone(), 1);
    let hub = crate::chat::Hub::new("test", db.clone(), world.clone());
    let pilots = crate::lua::host::pilots::Pilots::new(&db, hub).await.unwrap();
    let resources = Resources { db: db.clone(), sde: sde.clone(), world, pilots, store_value_limit_bytes: 65536 };
    let root = std::env::temp_dir().join(format!("killmarks-content-{}", crate::handshake::random_u64()));
    std::fs::create_dir_all(&root).unwrap();
    let config = infinity_config::lua::LuaConfig { scripts_dir: root.to_string_lossy().into_owned(), ..Default::default() };
    let catalogue = crate::lua::catalogue::Catalogue::load(&db, &config, &sde).await.unwrap();
    assert!(Host::new(config.clone(), resources.clone(), catalogue.clone()).await.is_err());
    crate::services::tests::fixture::install_required_killmark_content(&root);
    let entry = root.join("auto_killmarks.lua");
    let data = root.join("content/auto_killmarks/data/policy.json");
    let policy = root.join("content/auto_killmarks/policy.lua");
    let registration = std::fs::read_to_string(&entry).unwrap();
    let authored = std::fs::read_to_string(&data).unwrap();
    let v1 = format!("test-{}-1", crate::handshake::random_u64());
    let v2 = format!("{v1}-2");
    let set_version = |version: &str| {
        std::fs::write(&entry, registration.replace("content_version = '1'", &format!("content_version = '{version}'"))).unwrap();
        std::fs::write(&data, authored.replace("\"version\": \"1\"", &format!("\"version\": \"{version}\""))).unwrap();
    };
    set_version(&v1);
    let host = Host::new(config, resources, catalogue).await.unwrap();
    let old = PinnedPolicy::pin(host.snapshot(), "auto_killmarks").unwrap();
    let original = old.killmarks().unwrap().clone();
    host.reload().await.unwrap();
    let same = PinnedPolicy::pin(host.snapshot(), "auto_killmarks").unwrap();
    assert!(Arc::ptr_eq(&original, same.killmarks().unwrap()));
    let current = host.snapshot();
    std::fs::remove_file(&entry).unwrap();
    assert!(host.reload().await.is_err());
    assert!(Arc::ptr_eq(&current, &host.snapshot()));
    set_version(&v1);
    std::fs::write(&data, "{").unwrap();
    assert!(host.reload().await.is_err());
    assert!(Arc::ptr_eq(&current, &host.snapshot()));
    set_version(&v1);
    std::fs::write(&entry, format!("{}\n{}", std::fs::read_to_string(&entry).unwrap(), std::fs::read_to_string(&entry).unwrap())).unwrap();
    assert!(host.reload().await.is_err());
    assert!(Arc::ptr_eq(&current, &host.snapshot()));
    set_version(&v1);
    std::fs::write(&entry, format!("{}\nregister.rpc('bad','claim',function() end)", std::fs::read_to_string(&entry).unwrap())).unwrap();
    assert!(host.reload().await.is_err());
    assert!(Arc::ptr_eq(&current, &host.snapshot()));
    set_version(&v1);
    let source = std::fs::read_to_string(&policy).unwrap();
    std::fs::write(&policy, format!("{source}\n-- changed bytes\n")).unwrap();
    assert!(host.reload().await.is_err());
    assert!(Arc::ptr_eq(&current, &host.snapshot()));
    std::fs::write(&policy, source).unwrap();
    std::fs::write(&entry, registration.replace("key = 'auto_killmarks'", "key = 'wrong' ")).unwrap();
    assert!(host.reload().await.is_err());
    assert!(Arc::ptr_eq(&current, &host.snapshot()));
    set_version(&v2);
    host.reload().await.unwrap();
    let new = PinnedPolicy::pin(host.snapshot(), "auto_killmarks").unwrap();
    assert_eq!(old.version(), v1);
    assert_eq!(new.version(), v2);
    assert!(Arc::ptr_eq(&original, old.killmarks().unwrap()));
    assert!(!Arc::ptr_eq(&original, new.killmarks().unwrap()));
    let restarted_catalogue = crate::lua::catalogue::Catalogue::load(&db, &host.config, &sde).await.unwrap();
    let restarted = Host::new(host.config.clone(), host.resources.clone(), restarted_catalogue).await.unwrap();
    let retained = restarted.policies().resolve("auto_killmarks", &v1).unwrap();
    assert_eq!(retained.killmarks().unwrap().excluded_victim_groups, original.excluded_victim_groups);
    std::fs::remove_dir_all(root).unwrap();
}
