//! Real independent eject RPC flows, persisted custody and cold restoration.
use super::*;
use super::super::tests::fixture::CargoFixture;
use {infinity_storage::dao::items::{creation, loot_rights::{self, LootRights}, persistent_debris::{self, DebrisKind, DebrisMeta}}, crate::{services::crimewatch::control::{self, SafetyLevel}, tests::catch_scenario}};

async fn call(b: &mut CargoFixture, parent: i64, item: i64) -> CallResult {
    let args = [Value::Int(parent), Value::Int(item)];
    crate::services::dispatch(&mut b.f.client, &Call { request: None, service: "eject", method: "LaunchShipOrContainerFromWreckOrContainer",
        args: &args, kwargs: &Value::None, bound: false, bind_params: None }).await
}

/// Seed a valid pre-existing persistent source, not a transient NPC inventory.
/// Player actions below enter the public dispatch, using its real pilot and actor.
async fn root(b: &CargoFixture, owner: i64, kind: i32) -> i64 {
    let radius = b.f.sde.types.get(kind).and_then(|ty| ty.radius)
        .unwrap_or(f64::from(crate::services::combat::groups_health::wreck::DEBRIS_DEFAULT_RADIUS)) as f32;
    let host = b.f.world.ball(b.f.system, b.f.ship).await.unwrap();
    let pos = crate::space::add(host.pos, [f64::from(host.radius) + f64::from(radius) + 1.0, 0.0, 0.0]);
    let id = creation::positioned(&b.f.db, kind, owner, b.f.system, pos).await.unwrap();
    loot_rights::insert(&b.f.db, id, &LootRights { owner, corporation: None, fleet: None, abandoned: false }).await.unwrap();
    if b.f.sde.types.get(kind).unwrap().group_id == Some(GROUP_WRECK) {
        let born = infinity_core::time::filetime_now();
        persistent_debris::insert(&b.f.db, &DebrisMeta { root: id, source_ship_id: id, killmail_id: None,
            kind: DebrisKind::Wreck, created_at: born,
            expires_at: born + infinity_core::time::filetime_ticks_from_seconds(crate::lua::content::ship_loss::DEBRIS_LIFETIME_SECONDS) }).await.unwrap();
    }
    b.f.world.add_ship(b.f.system, crate::services::combat::groups_health::wreck::debris_ball(
        id, kind, owner, 1, pos, radius, None, false, infinity_core::time::now_ms())).await.unwrap();
    id
}

fn hull_type(b: &CargoFixture) -> i32 {
    b.f.sde.types.iter().filter(|ty| ty.published == Some(true) && ty.category_id == Some(CATEGORY_SHIP)
        && ty.group_id != Some(GROUP_CAPSULE) && ty.group_id.map(i64::from) != Some(GROUP_STRATEGIC_CRUISER)
        && b.f.sde.is_tradable(ty.type_id) && crate::services::inventory::holds::accepts(&b.f.sde, FLAG_SHIP_HANGAR, ty.type_id))
        .min_by(|a, b| a.volume.unwrap_or(f64::MAX).total_cmp(&b.volume.unwrap_or(f64::MAX))).unwrap().type_id
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with real SDE and published content; run this exact test in its own process"]
async fn release_hulls_and_box_preserves_assets_recovery_and_cold_identity() {
    let mut b = CargoFixture::with_hold_attributes(&[dogma::ATTR_FLEET_HANGAR_CAPACITY, dogma::ATTR_SHIP_MAINTENANCE_BAY_CAPACITY]).await;
    let result = catch_scenario(Box::pin(async {
        let (owner, active, system) = (b.f.owner, b.f.ship, b.f.system);
        b.f.set(active, dogma::ATTR_SHIP_MAINTENANCE_BAY_CAPACITY, 1e9).await;
        let wreck_type = b.f.sde.types.iter().filter(|ty| ty.group_id == Some(GROUP_WRECK))
            .min_by(|a, b| a.radius.unwrap_or(f64::MAX).total_cmp(&b.radius.unwrap_or(f64::MAX))).unwrap().type_id;
        let parent = root(&b, owner, wreck_type).await;
        let parent_meta = persistent_debris::get(&b.f.db, parent).await.unwrap().unwrap();
        let parent_rights = loot_rights::get(&b.f.db, parent).await.unwrap().unwrap();
        let kind = hull_type(&b);
        let assembled = creation::rookie_ship(&b.f.db, kind, owner, parent, FLAG_CARGO).await.unwrap();
        infinity_storage::dao::items::ship_assembly::begin_new(&b.f.db, &[assembled]).await.unwrap();
        let assembly = infinity_storage::dao::items::ship_appearance::load(&b.f.db, assembled).await.unwrap().unwrap().assembly;
        let boxed = creation::rookie_ship(&b.f.db, b.box_type, owner, parent, FLAG_CARGO).await.unwrap();
        let stack = infinity_storage::dao::items::transfers::insert(&b.f.db, kind, owner, parent, FLAG_CARGO, 3).await.unwrap();
        let mut children = Vec::new();
        for destination in [assembled, boxed, parent] {
            children.push(infinity_storage::dao::items::transfers::insert(&b.f.db, b.commodity, owner, destination, FLAG_CARGO, 1).await.unwrap());
        }
        let session: Vec<_> = b.f.client.session.attributes().map(|(k, v)| (k.to_owned(), v.clone())).collect();
        assert!(call(&mut b, boxed, assembled).await.is_err());
        assert_eq!(b.row(assembled).await.location_id, parent);
        for id in [assembled, boxed, stack] { assert_eq!(call(&mut b, parent, id).await.unwrap(), Value::None); }
        let split = infinity_storage::dao::items::space_ships::unpiloted(&b.f.db, system).await.unwrap().into_iter()
            .find(|ship| ship.owner_id == owner && ship.type_id == kind && ship.item_id != assembled).unwrap().item_id;
        assert_ne!(split, stack);
        assert_eq!((b.row(stack).await.location_id, b.row(stack).await.quantity, b.row(stack).await.singleton), (parent, 2, false));
        assert!(infinity_storage::dao::items::ship_appearance::load(&b.f.db, split).await.unwrap().unwrap().assembly.is_some());
        assert_eq!(infinity_storage::dao::items::ship_appearance::load(&b.f.db, assembled).await.unwrap().unwrap().assembly, assembly);
        for id in [assembled, boxed, split] {
            let row = b.row(id).await;
            assert_eq!((row.owner_id, row.location_id, row.flag_id, row.quantity, row.singleton), (owner, system, 0, 1, true));
            let ball = b.f.world.ball(system, id).await.unwrap();
            assert!(ball.char_id.is_none());
            if id != boxed { assert!(!ball.interactive); }
        }
        for (child, destination) in children.iter().zip([assembled, boxed, parent]) {
            let row = b.row(*child).await;
            assert_eq!((row.owner_id, row.location_id, row.quantity), (owner, destination, 1));
        }
        assert_eq!(persistent_debris::get(&b.f.db, parent).await.unwrap().unwrap().expires_at, parent_meta.expires_at);
        assert_eq!(loot_rights::get(&b.f.db, parent).await.unwrap().unwrap().rights, parent_rights.rights);
        let box_state = b.root(boxed).await;
        assert_eq!(box_state.kind, KIND_PHYSICAL);
        let cold = World::new(b.f.db.clone(), b.f.sde.clone(), 1);
        cold.system(system).await.unwrap();
        for id in [assembled, boxed, split] { assert!(cold.ball(system, id).await.is_some()); }
        assert_eq!(cold.with(system, move |s| s.deployable(boxed).unwrap().current.expires_at).await, Some(box_state.expires_at));
        // Restore before recovery, then retire this observer so it cannot save
        // obsolete positions after the real consumer collects the roots.
        for id in [assembled, boxed, split, parent] { cold.remove_ball(system, id).await; }
        for id in [assembled, split] {
            assert_eq!(b.ship("ScoopToSMA", &[Value::Int(id)]).await.unwrap(), Value::None);
            assert_eq!((b.row(id).await.location_id, b.row(id).await.flag_id), (active, FLAG_SHIP_HANGAR));
        }
        assert_eq!(b.ship("Scoop", &[Value::Int(boxed)]).await.unwrap(), Value::None);
        assert_eq!((b.row(boxed).await.location_id, b.row(boxed).await.flag_id), (active, FLAG_CARGO));
        assert_eq!(b.row(children[0]).await.location_id, assembled);
        assert_eq!(b.row(children[1]).await.location_id, boxed);
        assert!(space_items::get(&b.f.db, boxed).await.unwrap().is_none());
        assert!(space_items::receipt(&b.f.db, box_state.deployment_id).await.unwrap().is_some());
        let restored = World::new(b.f.db.clone(), b.f.sde.clone(), 1);
        restored.system(system).await.unwrap();
        for id in [assembled, boxed, split] { assert!(restored.ball(system, id).await.is_none()); }
        restored.remove_ball(system, parent).await;
        assert_eq!(b.f.db.query_one("SELECT sum(quantity)::bigint AS n FROM game.items WHERE owner_id=$1 AND type_id=$2", &[&owner, &kind]).await.unwrap().get::<_, i64>("n"), 4);
        for (type_id, quantity) in [(b.box_type, 1_i64), (b.commodity, 3)] {
            assert_eq!(b.f.db.query_one("SELECT sum(quantity)::bigint AS n FROM game.items WHERE owner_id=$1 AND type_id=$2",
                &[&owner, &type_id]).await.unwrap().get::<_, i64>("n"), quantity);
        }
        assert_eq!(b.f.client.session.int("shipid"), Some(active));
        assert_eq!(b.f.client.session.attributes().map(|(k, v)| (k.to_owned(), v.clone())).collect::<Vec<_>>(), session);
        assert_eq!(infinity_storage::dao::characters::selection::ship_id(&b.f.db, owner).await.unwrap(), Some(active));
        // The client's second packaged source is the hangar-container type.
        let hangar = root(&b, owner, TYPE_HANGAR_CONTAINER).await;
        let unit = infinity_storage::dao::items::transfers::insert(&b.f.db, kind, owner, hangar, FLAG_CARGO, 1).await.unwrap();
        assert_eq!(call(&mut b, hangar, unit).await.unwrap(), Value::None);
        assert_eq!((b.row(unit).await.location_id, b.row(unit).await.singleton), (system, true));
        assert!(b.f.world.ball(system, unit).await.is_some());
        let ordinary = root(&b, owner, TYPE_CARGO_CONTAINER).await;
        let packaged = infinity_storage::dao::items::transfers::insert(&b.f.db, kind, owner, ordinary, FLAG_CARGO, 1).await.unwrap();
        assert!(call(&mut b, ordinary, packaged).await.is_err());
        assert_eq!((b.row(packaged).await.location_id, b.row(packaged).await.quantity, b.row(packaged).await.singleton), (ordinary, 1, false));
        let secure_type = b.f.sde.types.iter().find(|ty| ty.published == Some(true) && ty.group_id == Some(GROUP_SECURE_CARGO_CONTAINER)).unwrap().type_id;
        let secure = root(&b, owner, secure_type).await;
        let secured_hull = creation::rookie_ship(&b.f.db, kind, owner, secure, FLAG_CARGO).await.unwrap();
        assert!(call(&mut b, secure, secured_hull).await.is_err());
        assert_eq!(b.row(secured_hull).await.location_id, secure);
        // A packaged modular hull is still forbidden in space, without mutation.
        let modular = b.f.sde.types.iter().find(|ty| ty.published == Some(true) && ty.group_id.map(i64::from) == Some(GROUP_STRATEGIC_CRUISER)).unwrap().type_id;
        let denied = infinity_storage::dao::items::transfers::insert(&b.f.db, modular, owner, parent, FLAG_CARGO, 1).await.unwrap();
        assert!(call(&mut b, parent, denied).await.is_err());
        assert_eq!((b.row(denied).await.location_id, b.row(denied).await.singleton), (parent, false));
    })).await;
    b.cleanup().await;
    if let Err(panic) = result { std::panic::resume_unwind(panic); }
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with real SDE and published content; run this exact test in its own process"]
async fn foreign_root_full_refuses_partial_releases_with_one_consequence() {
    let mut b = CargoFixture::new().await;
    let mate = crate::services::tests::fixture::create(&b.f.db).await.unwrap();
    let parent = root(&b, mate.character, TYPE_CARGO_CONTAINER).await;
    let result = catch_scenario(Box::pin(async {
        let (owner, active, system) = (b.f.owner, b.f.ship, b.f.system);
        let boxed = creation::rookie_ship(&b.f.db, b.box_type, owner, parent, FLAG_CARGO).await.unwrap();
        let child = infinity_storage::dao::items::transfers::insert(&b.f.db, b.commodity, owner, boxed, FLAG_CARGO, 1).await.unwrap();
        let rights = loot_rights::get(&b.f.db, parent).await.unwrap().unwrap();
        control::clear(&b.f.db, &b.f.world, owner).await.unwrap();
        control::set_safety(&b.f.db, &b.f.world, owner, SafetyLevel::Full).await.unwrap();
        let (tx, mut notices) = tokio::sync::mpsc::unbounded_channel();
        let online = b.f.world.online_session(owner);
        b.f.world.register_pilot(owner, tx);
        b.f.world.set_online_session(owner, online);
        assert!(matches!(call(&mut b, parent, boxed).await, Err(CallError::User { dict, .. })
            if dict.iter().any(|(key, value)| key == "notify" && value.as_text().as_deref() == Some(infinity_core::messages::crimewatch::SAFETY_PREVENTS_ACTION))));
        assert_eq!((b.row(boxed).await.owner_id, b.row(boxed).await.location_id), (owner, parent));
        assert_eq!(b.row(child).await.location_id, boxed);
        assert!(b.f.world.ball(system, boxed).await.is_none());
        assert!(space_items::get(&b.f.db, boxed).await.unwrap().is_none());
        let refused = control::snapshot(&b.f.db, owner).await.unwrap();
        assert!(refused.suspect.is_none() && refused.loot_pending.is_none());
        assert!(notices.try_recv().is_err());
        control::set_safety(&b.f.db, &b.f.world, owner, SafetyLevel::Partial).await.unwrap();
        let before = infinity_core::time::filetime_now();
        assert_eq!(call(&mut b, parent, boxed).await.unwrap(), Value::None);
        let committed = control::snapshot(&b.f.db, owner).await.unwrap();
        let deadline = committed.suspect.unwrap();
        assert!(deadline > before && committed.loot_pending.is_none());
        assert_eq!((b.row(boxed).await.owner_id, b.row(boxed).await.location_id, b.row(child).await.location_id), (owner, system, boxed));
        assert_eq!(loot_rights::get(&b.f.db, parent).await.unwrap().unwrap().rights, rights.rights);
        assert_eq!(b.f.client.session.int("shipid"), Some(active));
        let journals: i64 = b.f.db.query_one("SELECT count(*) AS n FROM game.progress_events WHERE source_key LIKE $1",
            &[&format!("LootTaken:{owner}/{boxed}/%")]).await.unwrap().get("n");
        assert_eq!(journals, 1);
        let mut flag_notices = 0;
        while let Ok((event, _)) = notices.try_recv() { if event == "OnCriminalTimerUpdate" { flag_notices += 1; } }
        assert_eq!(flag_notices, 1);
        assert!(call(&mut b, parent, boxed).await.is_err());
        assert_eq!(control::snapshot(&b.f.db, owner).await.unwrap().suspect, Some(deadline));
        assert_eq!(b.f.db.query_one("SELECT count(*) AS n FROM game.progress_events WHERE source_key LIKE $1",
            &[&format!("LootTaken:{owner}/{boxed}/%")]).await.unwrap().get::<_, i64>("n"), 1);
        assert!(b.ship("Scoop", &[Value::Int(boxed)]).await.is_ok());
        assert!(b.empty(parent).await);
    })).await;
    b.f.world.remove_ball(b.f.system, parent).await;
    let db = b.f.db.clone();
    b.cleanup().await;
    crate::services::tests::fixture::cleanup(&db, mate).await.unwrap();
    if let Err(panic) = result { std::panic::resume_unwind(panic); }
}
