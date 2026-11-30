//! Named physical remains and the immutable loss outcome agree after real pod death.
use super::*;

pub(super) async fn assert_produced(db: &Db, world: &World, system: i64, owner: i64,
    source: i64, kind: i32, position: [f64; 3]) -> i64 {
    let meta = infinity_storage::dao::items::persistent_debris::by_source(db, source).await.unwrap().unwrap();
    assert_eq!(meta.kind, infinity_storage::dao::items::persistent_debris::DebrisKind::Corpse);
    let physical = infinity_storage::dao::killmails::loss::of_source(db, source).await.unwrap().unwrap().outcome.unwrap();
    assert_eq!(physical.source.position, position);
    assert_eq!(physical.source.lethal_at, meta.created_at);
    assert_eq!(physical.debris, Some(infinity_storage::dao::killmails::loss::DebrisOutcome { root: meta.root, expires_at: meta.expires_at }));
    assert_eq!(meta.expires_at - meta.created_at,
        infinity_core::time::filetime_ticks_from_seconds(crate::lua::content::ship_loss::DEBRIS_LIFETIME_SECONDS));
    let root = infinity_storage::dao::items::loot_rights::root(db, meta.root).await.unwrap().unwrap();
    assert_eq!((root.owner_id, root.type_id, root.location_id, root.pos, root.empty), (owner, kind, system, position, true));
    assert!(root.rights.is_none());
    let name: String = db.query_one("SELECT name FROM game.characters WHERE character_id=$1", &[&owner]).await.unwrap().get("name");
    let location = infinity_storage::dao::characters::social::locations(db, &[meta.root]).await.unwrap().pop().unwrap();
    assert_eq!(location.name.as_deref(), Some(name.as_str()));
    let ball = world.ball(system, meta.root).await.unwrap();
    assert_eq!(ball.pos, position);
    assert_eq!(ball.slim.iter().find(|(key, _)| *key == "name").map(|(_, value)| value), Some(&Value::unicode(name)));
    assert!(!ball.slim.iter().any(|(key, _)| matches!(*key, "launcherID" | "isEmpty" | "lootRights")));
    meta.root
}
