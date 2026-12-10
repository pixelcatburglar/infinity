//! Compact real slash/RPC flows using the shared live-pilot fixture.
use super::super::*;
use crate::services::{drones::tests::fixture::Fixture}; use infinity_service::call::{Call, CallResult}; use infinity_service::identity::Identity;
use crate::services::slash::tests::support::rpc;
use crate::services::tests::fixture as service_fixture;
use infinity_core::{consts::{CATEGORY_CHARGE, FLAG_CARGO, GM_ROLES, GROUP_MOON, TYPE_CARGO_CONTAINER}, session::OnlineSession};
use marshal::Value;

async fn prepare(f: &mut Fixture) -> i64 {
    let row = f.sde.map.system(f.system).unwrap();
    f.client.login.role = GM_ROLES;
    f.client.session.apply(vec![("userid", Value::Int(f.account)),
        ("constellationid", Value::Int(row.constellation_id.unwrap())), ("regionid", Value::Int(row.region_id.unwrap()))]);
    let session = OnlineSession::from_session(&f.client.session).unwrap();
    crate::services::presence::online(&Identity::from_session(&f.client.session), &f.world, &f.client.chat, f.client.notify_tx.clone(), None, session);
    f.client.session.int("shipid").unwrap()
}

async fn call(c: &mut Client, service: &str, method: &str, args: &[Value]) -> CallResult {
    let kwargs = Value::None;
    crate::services::dispatch(c, &Call { request: None, service, method, args, kwargs: &kwargs, bound: false, bind_params: None }).await
}

fn field(row: &Value, name: &str) -> i64 { infinity_service::values::value_field(row, name).unwrap().as_int().unwrap() }

async fn position(f: &Fixture, hull: i64) -> [f64; 3] {
    let system = f.client.session.int("solarsystemid").unwrap();
    f.world.with(system, move |s| s.sample_position(hull).unwrap()).await.unwrap()
}

/// Stay beyond every static collision sphere rather than inside the system's sun.
fn safe_point(sde: &infinity_sde::Sde, system: i64) -> [f64; 3] {
    let bound = sde.map.celestials(system).map(|body| {
        body.x.unwrap().abs().max(body.y.unwrap().abs()).max(body.z.unwrap().abs())
            + f64::from(sde.celestial_radius(body))
    }).fold(0.0_f64, f64::max).ceil();
    let margin = 1.0e9;
    [bound + margin, bound + margin * 2.0, bound + margin * 3.0]
}

async fn cleanup_resources(db: &crate::db::Db, folders: &[i64], groups: &[i64], owner: Option<service_fixture::Fixture>) -> Result<(), infinity_storage::Error> {
    for &folder in folders { infinity_storage::dao::bookmarks::delete_folder(db, folder).await?; }
    db.execute("DELETE FROM game.access_group_logs WHERE group_id=ANY($1)", &[&groups]).await?;
    for &group in groups { infinity_storage::dao::access_groups::delete(db, group).await?; }
    if let Some(owner) = owner { service_fixture::cleanup(db, owner).await?; }
    Ok(())
}

async fn finish(mut f: Fixture, scenario: std::thread::Result<()>, resources: Result<(), infinity_storage::Error>) {
    if let Err(error) = &resources { eprintln!("transport fixture resource cleanup failed: {error}"); }
    // The scenario may have failed in another system. Let the shared teardown
    // remove the live hull there, not only in the fixture's original system.
    if let Some(system) = f.client.session.int("solarsystemid") { f.system = system; }
    f.cleanup().await;
    if let Err(panic) = scenario { std::panic::resume_unwind(panic); }
    resources.unwrap();
}

/// Assert the player-visible location and retained cargo around a refused request.
async fn refuses(f: &mut Fixture, hull: i64, cargo: i64, line: &str) {
    let session = OnlineSession::from_session(&f.client.session).unwrap();
    let assets = async |f: &Fixture| f.db.query("SELECT item_id,owner_id,location_id,flag_id,quantity FROM game.items WHERE item_id=ANY($1) ORDER BY item_id", &[&&[hull, cargo][..]]).await.unwrap()
        .iter().map(|row| (row.get::<_, i64>("item_id"), row.get::<_, i64>("owner_id"), row.get::<_, i64>("location_id"), row.get::<_, i32>("flag_id"), row.get::<_, i64>("quantity"))).collect::<Vec<_>>();
    let before = assets(f).await;
    assert!(rpc(&mut f.client, line).await.is_err(), "{line}");
    assert_eq!(OnlineSession::from_session(&f.client.session).unwrap(), session);
    assert_eq!(f.world.online_session(f.owner).unwrap(), session);
    assert_eq!(assets(f).await, before);
    assert_eq!(f.client.session.int("shipid"), Some(hull));
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run serially"]
async fn self_destinations_resolve_names_ancestry_coordinates_and_station_refusals() {
    let mut f = Fixture::real_system().await;
    let scenario = crate::tests::catch_scenario(async {
    let hull = prepare(&mut f).await;
    let source = f.system;
    let charge = f.sde.types.iter().find(|t| t.published == Some(true) && t.category_id == Some(CATEGORY_CHARGE)).unwrap().type_id;
    let container = infinity_storage::dao::items::creation::rookie_ship(&f.db, TYPE_CARGO_CONTAINER, f.owner, hull, FLAG_CARGO).await.unwrap();
    let cargo = infinity_storage::dao::items::transfers::insert(&f.db, charge, f.owner, container, FLAG_CARGO, 7).await.unwrap();
    let origin = safe_point(&f.sde, source);
    rpc(&mut f.client, &format!("/tr pos={},{},{}", origin[0], origin[1], origin[2])).await.unwrap();
    assert_eq!(position(&f, hull).await, origin);
    rpc(&mut f.client, "/tr offset=1,2,3").await.unwrap();
    assert_eq!(position(&f, hull).await, crate::space::add(origin, [1.0, 2.0, 3.0]));
    let raw = crate::space::add(origin, [1.0e6, 2.0e6, 3.0e6]);
    rpc(&mut f.client, &format!("/tr me {} {} {}", raw[0], raw[1], raw[2])).await.unwrap();
    rpc(&mut f.client, &format!("/tr {cargo} offset=10,20,30")).await.unwrap();
    assert_eq!(position(&f, hull).await, crate::space::add(raw, [10.0, 20.0, 30.0]));
    rpc(&mut f.client, &format!("/tr {} offset=0,1,0", f.owner)).await.unwrap();
    assert_eq!(position(&f, hull).await, crate::space::add(raw, [10.0, 21.0, 30.0]));
    refuses(&mut f, hull, cargo, "/tr pos=NaN,0,0").await;
    let structure_type = f.sde.types.iter().find(|ty| ty.published == Some(true) && ty.category_id == Some(65)).unwrap().type_id;
    let structure = infinity_storage::dao::items::creation::rookie_ship(&f.db, structure_type, f.owner, hull, FLAG_CARGO).await.unwrap();
    refuses(&mut f, hull, cargo, &format!("/tr {structure}")).await;
    // Select a genuine named moon from the authoritative startup inputs rather
    // than embedding a captured name or inventing one in the fixture.
    let naming = infinity_storage::dao::sde::map::names::rows(&f.db).await.unwrap();
    let named = naming.iter().find(|row| row.group_id == Some(GROUP_MOON) && row.explicit_name[0].as_deref()
        .is_some_and(|name| f.sde.map.find_location(name).ok().flatten() == Some(row.item_id))).unwrap();
    let (system, name) = (named.system_id.unwrap(), named.explicit_name[0].as_ref().unwrap());
    let moon = f.sde.map.celestial(named.item_id).unwrap();
    let anchor = [moon.x.unwrap(), moon.y.unwrap(), moon.z.unwrap()];
    rpc(&mut f.client, &format!("/tr \"{name}\"")).await.unwrap();
    assert_eq!(f.client.session.int("solarsystemid"), Some(system));
    let offset = crate::space::sub(safe_point(&f.sde, system), anchor);
    rpc(&mut f.client, &format!("/tr \"{name}\" offset={},{},{}", offset[0], offset[1], offset[2])).await.unwrap();
    assert_eq!(position(&f, hull).await, crate::space::add(anchor, offset));
    rpc(&mut f.client, &format!("/tr {} offset={},{},{}", named.item_id, offset[0], offset[1], offset[2])).await.unwrap();
    assert_eq!(position(&f, hull).await, crate::space::add(anchor, offset));
    // A gate uses its destination-system name; distinct IDs must not be guessed.
    let ambiguous = f.sde.map.systems().filter_map(|s| s.name.as_deref()).find(|name| f.sde.map.find_location(name).is_err()).unwrap().to_owned();
    refuses(&mut f, hull, cargo, &format!("/tr \"{ambiguous}\"")).await;
    let agent = f.sde.characters.npc_characters().find(|npc| npc.is_agent && !npc.deleted && npc.name.is_some()
        && crate::services::missions::agent(npc.character_id).is_some_and(|a| f.sde.map.station(a.station_id).is_some())
        && f.sde.map.find_location(npc.name.as_deref().unwrap()).ok().flatten() == Some(npc.character_id)).unwrap();
    let (name, station) = (agent.name.clone().unwrap(), crate::services::missions::agent(agent.character_id).unwrap().station_id);
    rpc(&mut f.client, &format!("/tr \"{name}\"")).await.unwrap();
    assert_eq!(f.client.session.int("stationid"), Some(station));
    refuses(&mut f, hull, cargo, "/tr offset=1,2,3").await;
    refuses(&mut f, hull, cargo, &format!("/tr {station} offset=1,2,3")).await;
    rpc(&mut f.client, "/tr me").await.unwrap();
    assert_eq!(f.client.session.int("stationid"), Some(station));
    // Raw coordinates work while docked, using the real station's system.
    let raw = safe_point(&f.sde, f.client.session.int("solarsystemid2").unwrap());
    rpc(&mut f.client, &format!("/tr {} {} {}", raw[0], raw[1], raw[2])).await.unwrap();
    assert_eq!(position(&f, hull).await, raw);
    rpc(&mut f.client, &format!("/tr {source}")).await.unwrap();
    let row = f.db.query_one("SELECT location_id,quantity,owner_id FROM game.items WHERE item_id=$1", &[&cargo]).await.unwrap();
    assert_eq!((row.get::<_, i64>("location_id"), row.get::<_, i64>("quantity"), row.get::<_, i64>("owner_id")), (container, 7, f.owner));
    }).await;
    finish(f, scenario, Ok(())).await;
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run serially"]
async fn shared_bookmarks_follow_current_items_and_enforce_use_expiry_and_subfolders() {
    let mut f = Fixture::real_system().await;
    let mut other_owner = None;
    let mut folders = Vec::new();
    let mut groups = Vec::new();
    let scenario = crate::tests::catch_scenario(async {
    let hull = prepare(&mut f).await;
    let origin = safe_point(&f.sde, f.system);
    rpc(&mut f.client, &format!("/tr pos={},{},{}", origin[0], origin[1], origin[2])).await.unwrap();
    let owner = crate::services::tests::fixture::create(&f.db).await.unwrap();
    other_owner = Some(owner);
    let login = crate::handshake::Login { user_id: owner.account, user_name: owner.account.to_string(), role: 0,
        client_id: owner.character, session_id: owner.character, language_id: "EN".into() };
    let (_listener, _peer, mut other) = crate::services::tests::connected_client(f.db.clone(), f.sde.clone(), f.world.clone(), f.client.cfg.clone(), login).await;
    other.session.apply(vec![("charid", Value::Int(owner.character)), ("solarsystemid", Value::Int(f.system)), ("solarsystemid2", Value::Int(f.system))]);
    let admin = call(&mut other, "ownerGroupManager", "Create", &[Value::unicode("transport-admin"), Value::unicode("")]).await.unwrap().as_int().unwrap();
    groups.push(admin);
    let use_group = call(&mut other, "ownerGroupManager", "Create", &[Value::unicode("transport-use"), Value::unicode("")]).await.unwrap().as_int().unwrap();
    groups.push(use_group);
    let folder = field(&call(&mut other, "accessGroupBookmarkMgr", "AddFolder", &[Value::Bool(false), Value::unicode("transport"), Value::unicode(""), Value::Int(admin), Value::None, Value::Int(use_group), Value::None]).await.unwrap(), "folderID");
    folders.push(folder);
    let subfolder = field(&call(&mut other, "accessGroupBookmarkMgr", "CreateSubfolder", &[Value::Int(folder), Value::unicode("live")]).await.unwrap(), "subfolderID");
    let bookmark = call(&mut other, "beyonce", "BookmarkLocation", &[Value::Int(hull), Value::Int(folder), Value::unicode("hull"), Value::unicode(""), Value::None, Value::Int(subfolder)]).await.unwrap().items().unwrap()[0].as_int().unwrap();
    let charge = f.sde.types.iter().find(|t| t.published == Some(true) && t.category_id == Some(CATEGORY_CHARGE)).unwrap().type_id;
    let cargo = infinity_storage::dao::items::transfers::insert(&f.db, charge, f.owner, hull, FLAG_CARGO, 7).await.unwrap();
    refuses(&mut f, hull, cargo, &format!("/tr bm={bookmark}")).await;
    call(&mut other, "ownerGroupManager", "AddMembers", &[Value::Int(use_group), Value::Dict(vec![(Value::Int(f.owner), Value::Int(0))])]).await.unwrap();
    // Move through the real actor stream without flushing the saved item position.
    let system = f.system;
    let moved = crate::space::add(origin, [1.0e6, 2.0e6, 3.0e6]);
    f.world.with(system, move |s| s.set_ball_position(hull, moved, |_, _| true)).await.unwrap();
    // SetBallPosition applies on the next whole destiny tick, not a 200 ms timer.
    assert!(f.world.after(system, 1_100).await);
    let live = position(&f, hull).await;
    assert_eq!(live, moved);
    rpc(&mut f.client, &format!("/tr bookmark:{bookmark} offset=10,20,30")).await.unwrap();
    assert_eq!(position(&f, hull).await, [live[0] + 10.0, live[1] + 20.0, live[2] + 30.0]);
    // The caller's own-ship bookmark is a point and must keep its saved coordinates.
    let personal = field(&call(&mut f.client, "accessGroupBookmarkMgr", "AddFolder", &[Value::Bool(true), Value::unicode("personal"), Value::unicode(""), Value::None, Value::None, Value::None, Value::None]).await.unwrap(), "folderID");
    folders.push(personal);
    let point = call(&mut f.client, "beyonce", "BookmarkLocation", &[Value::Int(hull), Value::Int(personal), Value::unicode("point"), Value::unicode(""), Value::None]).await.unwrap().items().unwrap()[0].as_int().unwrap();
    let saved = position(&f, hull).await;
    let away = crate::space::add(origin, [4.0e6, 5.0e6, 6.0e6]);
    rpc(&mut f.client, &format!("/tr pos={},{},{}", away[0], away[1], away[2])).await.unwrap();
    rpc(&mut f.client, &format!("/tr {point}")).await.unwrap();
    assert_eq!(position(&f, hull).await, saved);
    // A normally persisted bookmark that expired before the current session.
    let now = infinity_core::time::filetime_now();
    let expired = infinity_storage::dao::bookmarks::add(&f.db, &infinity_storage::dao::bookmarks::NewBookmark {
        folder: personal, subfolder: None, creator: f.owner, item: None, type_id: None,
        system, pos: saved, memo: "expired", note: "", created: now - 1, expiry: Some(now),
    }).await.unwrap().bookmark_id;
    refuses(&mut f, hull, cargo, &format!("/tr bm:{expired}")).await;
    call(&mut other, "ownerGroupManager", "DeleteMembers", &[Value::Int(use_group), Value::list([Value::Int(f.owner)])]).await.unwrap();
    refuses(&mut f, hull, cargo, &format!("/tr bm={bookmark}")).await;
    call(&mut other, "ownerGroupManager", "AddMembers", &[Value::Int(use_group), Value::Dict(vec![(Value::Int(f.owner), Value::Int(0))])]).await.unwrap();
    call(&mut other, "accessGroupBookmarkMgr", "DeleteSubfolder", &[Value::Int(folder), Value::Int(subfolder)]).await.unwrap();
    refuses(&mut f, hull, cargo, &format!("/tr bookmark={bookmark}")).await;
    // Remove via their public owner routes before shared account cleanup.
    call(&mut other, "accessGroupBookmarkMgr", "DeleteFolder", &[Value::Int(folder)]).await.unwrap();
    call(&mut f.client, "accessGroupBookmarkMgr", "DeleteFolder", &[Value::Int(personal)]).await.unwrap();
    }).await;
    let resources = cleanup_resources(&f.db, &folders, &groups, other_owner).await;
    finish(f, scenario, resources).await;
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run serially"]
async fn other_character_transport_uses_real_owner_and_refuses_unauthorized_or_unavailable() {
    let mut f = Fixture::real_system().await;
    let issuer_hull = prepare(&mut f).await;
    let owner = service_fixture::create(&f.db).await.unwrap();
    let station_row = f.sde.map.stations().find(|station| station.solar_system_id.is_some()
        && station.constellation_id.is_some() && station.region_id.is_some()).unwrap();
    let (station, station_system, constellation, region) = (station_row.station_id, station_row.solar_system_id.unwrap(),
        station_row.constellation_id.unwrap(), station_row.region_id.unwrap());
    let type_id = f.world.ball(f.system, issuer_hull).await.unwrap().type_id;
    let hull = infinity_storage::dao::items::creation::rookie_ship(&f.db, type_id, owner.character, station, infinity_core::consts::FLAG_HANGAR).await.unwrap();
    infinity_storage::dao::characters::selection::set_ship(&f.db, owner.character, hull).await.unwrap();
    f.db.execute("UPDATE game.characters SET station_id=$2, solar_system_id=$3, constellation_id=$4, region_id=$5 WHERE character_id=$1",
        &[&owner.character, &station, &station_system, &constellation, &region]).await.unwrap();
    let login = crate::handshake::Login { user_id: owner.account, user_name: "transport-owner".into(), role: 0,
        client_id: owner.character, session_id: owner.character, language_id: "EN".into() };
    let (_listener, _peer, mut target) = crate::services::tests::connected_client(f.db.clone(), f.sde.clone(), f.world.clone(), f.client.cfg.clone(), login).await;
    target.change_session(vec![("userid", Value::Int(owner.account)), ("charid", Value::Int(owner.character)),
        ("corpid", Value::Int(1)), ("shipid", Value::Int(hull)), ("stationid", Value::Int(station)),
        ("solarsystemid2", Value::Int(station_system)), ("constellationid", Value::Int(constellation)),
        ("regionid", Value::Int(region))]);
    let issuer_before = OnlineSession::from_session(&f.client.session).unwrap();
    let target_before = f.world.online_session(owner.character).unwrap();
    let line = format!("/tr {} pos=1000000000000000,0,0", owner.character);
    f.client.login.role = 0;
    assert!(rpc(&mut f.client, &line).await.is_err());
    f.client.login.role = GM_ROLES;
    assert!(rpc(&mut f.client, &line).await.is_err(), "presence without a live owner cannot move");
    assert_eq!(f.world.online_session(owner.character), Some(target_before));
    let mut registration = crate::live_sessions::register(owner.account, true).unwrap();
    registration.wait_for_predecessor().await;
    let run = target.run(registration);
    let scenario = crate::tests::catch_scenario(async {
        idle_owner_rpc(&mut f.client, &line).await;
        let live = f.world.online_session(owner.character).unwrap();
        assert_eq!((live.station_id, live.system_id, live.ship_id), (None, Some(f.system), Some(hull)));
        assert_eq!(f.world.ball(f.system, hull).await.unwrap().char_id, Some(owner.character));
        // A piloted hull ID must route back through that same owner, including
        // true station arrival, rather than moving its ball independently.
        idle_owner_rpc(&mut f.client, &format!("/tr {hull} {station}")).await;
        assert_eq!(f.world.online_session(owner.character).unwrap().station_id, Some(station));
        assert!(f.world.ball(f.system, hull).await.is_none());
        let saved: i64 = f.db.query_one("SELECT location_id FROM game.items WHERE item_id=$1", &[&hull]).await.unwrap().get("location_id");
        assert_eq!(saved, station);
        assert_eq!(OnlineSession::from_session(&f.client.session).unwrap(), issuer_before);
        let mut replacement = crate::live_sessions::register(owner.account, true).unwrap();
        assert!(rpc(&mut f.client, &line).await.is_err(), "cancelled generation is unavailable");
        replacement.wait_for_predecessor().await;
        assert!(rpc(&mut f.client, &line).await.is_err(), "offline target remains unavailable");
        drop(replacement);
    }).await;
    drop(run);
    let mut cleanup = crate::live_sessions::register(owner.account, true).unwrap();
    cleanup.wait_for_predecessor().await;
    drop(cleanup);
    service_fixture::cleanup(&f.db, owner).await.unwrap();
    finish(f, scenario, Ok(())).await;
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run serially"]
async fn dynamic_transport_preserves_brain_root_and_persistent_position() {
    let mut f = Fixture::real_system().await;
    let scenario = crate::tests::catch_scenario(async {
        prepare(&mut f).await;
        let system = f.system;
        let origin = safe_point(&f.sde, system);
        rpc(&mut f.client, &format!("/tr pos={},{},{}", origin[0], origin[1], origin[2])).await.unwrap();
        let npc_type = f.sde.types.iter().find(|ty| ty.category_id == Some(infinity_core::consts::CATEGORY_ENTITY)).unwrap().type_id;
        let before = f.world.with(system, |s| s.balls().map(|ball| ball.id).collect::<std::collections::HashSet<_>>()).await.unwrap();
        rpc(&mut f.client, &format!("/entity deploy 1 {npc_type}")).await.unwrap();
        let npc = f.world.with(system, move |s| s.balls().find(|ball| !before.contains(&ball.id) && s.is_npc(ball.id)).unwrap().id).await.unwrap();
        let npc_token = f.world.with(system, move |s| s.capture_ball(npc).unwrap()).await.unwrap();
        rpc(&mut f.client, &format!("/tr {npc} pos={},{},{}", origin[0] + 1.0e8, origin[1], origin[2])).await.unwrap();
        assert!(f.world.with(system, move |s| s.ball_token_current(npc_token) && s.is_npc(npc)).await.unwrap());
        // A persistent rigid container is dynamic even though it has no engine.
        rpc(&mut f.client, "/container").await.unwrap();
        let owner = f.owner;
        let root = f.world.with(system, move |s| s.balls().find(|ball| ball.owner_id == owner
            && ball.char_id.is_none() && s.persistent_generation(ball.id).is_some()).unwrap().id).await.unwrap();
        let (token, generation, metadata) = f.world.with(system, move |s| {
            let metadata = s.ball(root).unwrap().slim.clone();
            (s.capture_ball(root).unwrap(), s.persistent_generation(root), metadata)
        }).await.unwrap();
        rpc(&mut f.client, &format!("/tr {root} offset=100,200,300")).await.unwrap();
        let moved = f.world.with(system, move |s| {
            assert!(s.ball_token_current(token));
            assert_eq!(s.persistent_generation(root), generation);
            assert_eq!(s.ball(root).unwrap().slim, metadata);
            s.sample_position(root).unwrap()
        }).await.unwrap();
        f.world.flush_positions().await.unwrap();
        let saved = infinity_storage::dao::items::social::position(&f.db, root).await.unwrap().unwrap();
        assert_eq!([saved.x, saved.y, saved.z], moved);
        let cold = crate::space::World::new(f.db.clone(), f.sde.clone(), 1);
        cold.system(system).await.unwrap();
        assert_eq!(cold.ball(system, root).await.unwrap().pos, moved);
        // Static sources and cross-system destinations are refused as a whole.
        let celestial = f.sde.map.celestials(system).next().unwrap().item_id;
        assert!(rpc(&mut f.client, &format!("/tr {celestial} pos=1,2,3")).await.is_err());
        let foreign = f.sde.map.systems().find(|row| row.solar_system_id != system).unwrap().solar_system_id;
        assert!(rpc(&mut f.client, &format!("/tr {root} {foreign}")).await.is_err());
        assert_eq!(f.world.ball(system, root).await.unwrap().pos, moved);
    }).await;
    let npc_cleanup = rpc(&mut f.client, "/npcclear system").await;
    finish(f, scenario, Ok(())).await;
    npc_cleanup.unwrap();
}

/// Retry only intentional busy refusal while the real owner's previous
/// notification flush finishes. All other service failures fail the scenario.
async fn idle_owner_rpc(client: &mut Client, line: &str) {
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            match rpc(client, line).await {
                Ok(_) => break,
                Err(CallError::User { dict, .. }) if dict.iter().any(|(_, value)| value.as_text()
                    .is_some_and(|text| text == messages::gm::GM_TRANSPORT_TARGET_UNAVAILABLE)) => tokio::task::yield_now().await,
                Err(error) => panic!("owner relocation failed: {error:?}"),
            }
        }
    }).await.unwrap();
}
