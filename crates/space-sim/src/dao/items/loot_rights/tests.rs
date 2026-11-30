//! Real-PostgreSQL coverage for `game.loot_rights`: the plain insert and
//! read, the guarded single abandon transition, the same-transaction root
//! move before the old root's cascade, and the cold-restore positioned read.

use infinity_storage::dao::items::loot_rights::*;
use crate::db::Db;

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL"]
async fn rights_lifecycle_matches_producer_order() {
    crate::tests::init_config();
    let db = Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let rights = LootRights { owner: 42, corporation: Some(43), fleet: Some(44), abandoned: false };
    let root_id = infinity_storage::dao::items::creation::positioned(&db, 1, 42, 102, [0.0; 3]).await.unwrap();
    assert!(get(&db, root_id).await.unwrap().is_none());
    insert(&db, root_id, &rights).await.unwrap();
    let stored = get(&db, root_id).await.unwrap().unwrap();
    assert_eq!((stored.rights, stored.revision), (rights, 0));
    // A stale revision cannot abandon; already-abandoned reports none again.
    assert!(abandon(&db, root_id, 1).await.unwrap().is_none());
    let stored = abandon(&db, root_id, 0).await.unwrap().unwrap();
    assert!(stored.rights.abandoned && stored.revision == 1);
    assert!(abandon(&db, root_id, 1).await.unwrap().is_none());
    let replacement = infinity_storage::dao::items::creation::positioned(&db, 1, 42, 102, [1.0; 3]).await.unwrap();
    move_root(&db, root_id, replacement).await.unwrap();
    assert!(get(&db, root_id).await.unwrap().is_none());
    let moved = get(&db, replacement).await.unwrap().unwrap();
    assert_eq!((moved.rights, moved.revision), (stored.rights, 1));
    // The old root's deletion cascades its row only; the replacement's stays.
    db.execute("DELETE FROM game.items WHERE item_id=$1", &[&root_id]).await.unwrap();
    assert!(get(&db, replacement).await.unwrap().is_some());
    let roots = positioned_roots(&db, 102).await.unwrap();
    let found: Vec<_> = roots.iter().filter(|row| row.item_id == replacement).collect();
    assert_eq!((found.len(), found[0].empty, found[0].rights.is_some()), (1, true, true));
    let single = root(&db, replacement).await.unwrap().unwrap();
    assert_eq!((single.item_id, single.location_id, single.pos), (replacement, 102, [1.0; 3]));
    // Missing old metadata is the legacy case: move is a defined no-op and
    // the destination keeps its own row untouched.
    let legacy = infinity_storage::dao::items::creation::positioned(&db, 1, 42, 102, [2.0; 3]).await.unwrap();
    move_root(&db, legacy, replacement).await.unwrap();
    assert_eq!(get(&db, replacement).await.unwrap().unwrap().revision, 1);
    move_root(&db, legacy, legacy).await.unwrap();
    db.execute("DELETE FROM game.items WHERE item_id=ANY($1)", &[&vec![root_id, replacement, legacy]]).await.unwrap();
}
