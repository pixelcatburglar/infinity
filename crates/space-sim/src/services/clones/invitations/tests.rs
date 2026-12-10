//! Ship-clone installation and station-to-ship arrival against the real
//! published vat policy, real fitted bay, real online pilots and real rows.
use super::*;
use super::super::{policy, transition};
use infinity_core::time::filetime_now;
use infinity_storage::dao::items::{brain, creation, transfers};
use crate::services::effects::online;
use infinity_service::identity::Identity;
use crate::services::tests::fixture::{self, cleanup_ship, create_ship, ShipItemSpec, ShipLocation};
use crate::space::{Ball, WarpState, World, MODE_STOP};
use infinity_core::consts::{
    dogma::{ATTR_MAX_JUMP_CLONES, EFFECT_CLONE_JUMP_ACCEPTING},
    CATEGORY_IMPLANT, CATEGORY_MODULE, CATEGORY_SHIP, FLAG_FITTING_FIRST, FLAG_HANGAR, FLAG_IMPLANT,
    SKILL_INFOMORPH_PSYCHOLOGY, TYPE_CAPSULE,
};
use infinity_core::session::OnlineSession;
use std::sync::atomic::AtomicBool;

type Notices = tokio::sync::mpsc::UnboundedReceiver<(String, Vec<marshal::Value>)>;

/// A ship ball for a fixture hull admitted in the SDE's first system.
fn ball(id: i64, type_id: i32, owner: i64, x: f64) -> Ball {
    Ball { id, type_id, owner_id: owner, corp_id: 1, alliance_id: -1, char_id: Some(owner), signature_radius: None,
        mode: MODE_STOP, radius: 50.0, mass: 1e6, max_vel: 0.0, agility: 1.0, speed_fraction: 0.0, pos: [x, 0.0, 0.0],
        vel: [0.0; 3], old_pos: [x, 0.0, 0.0], old_vel: [0.0; 3], segment_acceleration: None, follow_id: 0, follow_range: 0.0,
        free: false, global: false, massive: true, interactive: true, warp: WarpState::default(), last_ms: 0,
        interpolation_anchor_ms: 0, effect_stamp: 0, cloak: 0, cloak_until: 0, health: [1.0; 3], launcher: 0, slim: Vec::new(), goto: [0.0; 3] }
}

/// The Lua host and its content publication are process-wide, so the shipped
/// vat package is published once per test process and every scenario reuses it.
/// The serialization uses the repository's async once cell, like the shared SDE
/// loader, so concurrent callers cannot both run the initialization. The
/// temporary scripts directory lives as long as the host that loaded it.
pub(super) async fn publish_vat_policy(db: &crate::db::Db, world: &std::sync::Arc<World>, fee: Option<i64>) -> &'static std::path::Path {
    static POLICY: tokio::sync::OnceCell<std::path::PathBuf> = tokio::sync::OnceCell::const_new();
    POLICY.get_or_init(|| async {
        let root = std::env::temp_dir().join(format!("vat-service-{}", crate::handshake::random_u64()));
        std::fs::create_dir_all(root.join("content/ship_clone_bays/data")).unwrap();
        let mut authored = include_str!("../../../../lua/content/ship_clone_bays/data/policy.json").to_owned();
        let mut controller = include_str!("../../../../lua/ship_clone_bays.lua").to_owned();
        if let Some(fee) = fee {
            let mut parsed: serde_json::Value = serde_json::from_str(&authored).unwrap();
            let version = format!("{}-fee-{fee}", parsed["version"].as_str().unwrap());
            controller = controller.replace(&format!("content_version = \"{}\"", parsed["version"].as_str().unwrap()), &format!("content_version = \"{version}\""));
            parsed["version"] = serde_json::Value::String(version);
            parsed["installation_fee_isk"] = serde_json::Value::from(fee);
            authored = serde_json::to_string_pretty(&parsed).unwrap();
        }
        for (target, source) in [
            ("ship_clone_bays.lua", controller.as_str()),
            ("content/ship_clone_bays/policy.lua", include_str!("../../../../lua/content/ship_clone_bays/policy.lua")),
            ("content/ship_clone_bays/data/policy.json", authored.as_str()),
            ("content/ship_clone_bays/messages.lua", include_str!("../../../../lua/content/ship_clone_bays/messages.lua")),
        ] { std::fs::write(root.join(target), source).unwrap(); }
        fixture::install_required_killmark_content(&root);
        let mut config = infinity_config::Config::default();
        config.lua.scripts_dir = root.to_string_lossy().into_owned();
        crate::lua::initialize_content(&config.lua, db, world.sde()).await.unwrap();
        crate::lua::start(&config, db, world.sde(), world, &crate::chat::Hub::new("vat-service", db.clone(), world.clone())).await.unwrap();
        root
    }).await.as_path()
}

/// Register the notification channel and the pilot binding, then publish the
/// session. `Pilots::set_online_session` ignores a character with no registered
/// notification row, so registration comes first.
fn go_online(world: &World, character: i64, ship: i64, station: Option<i64>, system: Option<i64>)
    -> (std::sync::Arc<crate::space::containment::PilotBinding>, Notices, crate::space::NotifyTx) {
    let (sender, receiver) = tokio::sync::mpsc::unbounded_channel();
    let session = OnlineSession { corp_account_key: None,
        character_id: character, user_id: None, session_id: character, ship_id: Some(ship), station_id: station,
        system_id: system, corporation_id: None, alliance_id: None, faction_id: None,
        fleet_id: None, role: 0, corporation_role: 0,
    };
    let (binding, sender) = go_online_sender(world, &session, sender);
    (binding, receiver, sender)
}

fn go_online_sender(world: &World, session: &OnlineSession, sender: crate::space::NotifyTx)
    -> (std::sync::Arc<crate::space::containment::PilotBinding>, crate::space::NotifyTx) {
    world.register_pilot(session.character_id, sender.clone());
    let binding = world.bind_pilot(session.character_id, sender.clone(), None, None).unwrap();
    world.set_online_session(session.character_id, Some(session.clone()));
    (binding, sender)
}

/// Admit one fixture hull into its live actor at `x`.
async fn admit_hull(world: &World, db: &crate::db::Db, system: i64, character: i64, ship: i64, type_id: i32, x: f64) {
    let row = infinity_storage::dao::items::space_ships::FreeShip { item_id: ship, type_id, owner_id: character, corporation_id: 0, alliance_id: -1, pos: [x, 0.0, 0.0] };
    let mut prepared = crate::services::ship::balls::piloted(db, world.sde().clone(), &row, character, 0.0).await.unwrap();
    prepared.ball = ball(ship, type_id, character, x);
    world.system(system).await.unwrap();
    world.with(system, move |s| prepared.install(s, |s, b| s.add_ship(b))).await.unwrap();
}

fn vat_module(sde: &infinity_sde::Sde) -> i32 {
    sde.types.iter().find(|ty| ty.category_id == Some(CATEGORY_MODULE)
        && ty.effects().iter().any(|effect| effect.effect_id == EFFECT_CLONE_JUMP_ACCEPTING))
        .expect("clone vat bay module in the SDE").type_id
}

fn ship_type(sde: &infinity_sde::Sde) -> i32 {
    sde.types.iter().find(|ty| ty.category_id == Some(CATEGORY_SHIP)).unwrap().type_id
}

/// A hull with the real bay fitted and a published facility, its pilot
/// registered and its ball admitted.
async fn fitted_host(db: &crate::db::Db, world: &World, sde: &infinity_sde::Sde, system: i64, x: f64)
    -> (fixture::ShipFixture, i64, std::sync::Arc<crate::space::containment::PilotBinding>, Notices, crate::space::NotifyTx, crate::space::clone_bays::FacilityFacts) {
    let module = vat_module(sde);
    let hull = ship_type(sde);
    let items = [ShipItemSpec { type_id: module, flag_id: FLAG_FITTING_FIRST, quantity: 1, singleton: true, online: true, attributes: &[] }];
    let host = create_ship(db, hull, ShipLocation::Space { system }, &items).await.unwrap();
    let mut result = None;
    let scenario = crate::tests::catch_scenario(async {
        let shown = go_online(world, host.character, host.ship, None, Some(system));
        admit_hull(world, db, system, host.character, host.ship, hull, x).await;
        let fitted = host.items[0];
        let generation = std::sync::Arc::new(AtomicBool::new(false));
        let fitted_host = crate::space::clone_bays::FacilityFacts { capacity: 8.0, range_m: 1_000.0, online: true, active: true };
        assert!(world.with(system, move |s| s.publish_clone_vat(host.ship, fitted, generation, fitted_host)).await.unwrap());
        result = Some((fitted, shown, fitted_host));
    }).await;
    if let Err(panic) = scenario {
        cleanup_ship(db, Some(world), host).await.unwrap();
        std::panic::resume_unwind(panic);
    }
    let (fitted, shown, fitted_host) = result.unwrap();
    (host, fitted, shown.0, shown.1, shown.2, fitted_host)
}

#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL pointing to an initialized dedicated database with SDE"]
async fn npc_role_zero_installs_once_for_the_pinned_payee() {
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = crate::tests::shared_sde(&db).await;
    let system = sde.map.systems().next().map(|system| system.solar_system_id).expect("SDE solar system");
    let world = World::new(db.clone(), sde.clone(), 1);
    let mut offered = offer_installation(&db, &world, &sde, system).await;
    let scenario = crate::tests::catch_scenario(async {
    let (guest, offerer) = (offered.guest.character, offered.offerer.character);
    let fee = crate::lua::content_policy("ship_clone_bays").unwrap().clone_bays().unwrap().installation_fee();
    call_clone(&mut offered, "AcceptShipCloneInstallation").await.expect("the accepted installation commits");
    let row = clone_dao::clones(&db, guest).await.unwrap().pop().unwrap();
    assert_eq!((row.owner_id, row.location_id, row.kind), (guest, offered.offerer.ship, clone_dao::CloneLocation::Ship));
    assert!(infinity_storage::dao::items::clones::list(&db, guest, row.clone_id).await.unwrap().is_empty());
    assert_eq!(db.query_one("SELECT balance::float8 AS balance FROM game.characters WHERE character_id=$1", &[&guest]).await.unwrap().get::<_, f64>("balance"), 1.0);
    assert_eq!(db.query_one("SELECT balance::float8 AS balance FROM game.characters WHERE character_id=$1", &[&offerer]).await.unwrap().get::<_, f64>("balance"), fee.wire_isk());
    let mut events = Vec::new();
    while let Ok((name, _)) = offered.notices.try_recv() { events.push(name); }
    assert_eq!(events.iter().filter(|name| name.as_str() == "OnShipJumpCloneInstallationDone").count(), 1);
    assert_eq!(events.iter().filter(|name| name.as_str() == "OnShipJumpCloneCacheInvalidated").count(), 1);
    assert!(world.with(system, move |s| s.pinned_clone_quote(guest).is_none()).await.unwrap());
    assert_eq!(ownership::resume_guest(&world, guest).await, ownership::ResumeResult::Absent);
    assert_eq!(clone_dao::clones(&db, guest).await.unwrap().len(), 1);
    assert_eq!(ownership::resume_guest(&world, guest).await, ownership::ResumeResult::Absent);
    assert_eq!(clone_dao::clones(&db, guest).await.unwrap().len(), 1);
    }).await;
    cleanup_offered(&db, &world, offered).await;
    if let Err(panic) = scenario { std::panic::resume_unwind(panic); }
}

/// The canonical native helper distinguishes the two real attempts the
/// installation settlement relies on.
#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL pointing to an initialized dedicated database with SDE"]
async fn native_attempt_status_separates_commit_from_rollback() {
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let committed = db.transaction(|tx, _: &mut ()| {
        Box::pin(async move {
            let attempt = infinity_storage::dao::transaction_attempt::current_in(tx).await.unwrap();
            tx.execute("SELECT 1", &[]).await.unwrap();
            Ok::<_, CallError>(attempt)
        })
    }, |attempt, ()| async move { Ok(attempt) }).await.unwrap();
    assert_eq!(infinity_storage::dao::transaction_attempt::status_in(&db, &committed).await.unwrap(), infinity_storage::dao::transaction_attempt::AttemptStatus::Committed);
    let slot: std::sync::Arc<std::sync::Mutex<Option<String>>> = std::sync::Arc::new(std::sync::Mutex::new(None));
    let rolled_back = db.transaction(|tx, _: &mut ()| {
        let slot = std::sync::Arc::clone(&slot);
        Box::pin(async move {
            let attempt = infinity_storage::dao::transaction_attempt::current_in(tx).await.unwrap();
            *infinity_core::poison::lock_or_exit(slot.lock()) = Some(attempt);
            Err::<(), CallError>(notify_error(infinity_core::messages::JUMP_CLONE_NOT_FOUND))
        })
    }, |(), ()| async move { Ok(()) }).await;
    assert!(rolled_back.is_err());
    let attempt = infinity_core::poison::lock_or_exit(slot.lock()).clone().expect("the aborted attempt kept its id");
    assert_eq!(infinity_storage::dao::transaction_attempt::status_in(&db, &attempt).await.unwrap(), infinity_storage::dao::transaction_attempt::AttemptStatus::Aborted);
}

#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL pointing to an initialized dedicated database with SDE"]
async fn station_to_ship_moves_the_real_implant_and_publishes_the_capsule() {
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = crate::tests::shared_sde(&db).await;
    // The source is a real station and the destination is that station's own
    // solar system, not an unrelated first system.
    let station = sde.map.stations().find(|station| station.solar_system_id.is_some()
        && station.constellation_id.is_some() && station.region_id.is_some()).expect("SDE station with full ancestry").station_id;
    let system = sde.map.station(station).and_then(|station| station.solar_system_id).expect("station system");
    let world = World::new(db.clone(), sde.clone(), 1);
    publish_vat_policy(&db, &world, None).await;
    let (carrier, _module, _carrier_binding, _carrier_notices, _carrier_sender, _facts) = fitted_host(&db, &world, &sde, system, 1_000.0).await;
    let jumper = fixture::create(&db).await.unwrap();
    let owner = jumper.character;
    // The jumper waits in the source station with a real boarded capsule.
    let capsule = creation::rookie_ship(&db, TYPE_CAPSULE, owner, station, FLAG_HANGAR).await.unwrap();
    db.execute("UPDATE game.characters SET ship_id=$2, station_id=$3, solar_system_id=$4, balance=$5::float8::numeric WHERE character_id=$1",
        &[&owner, &capsule, &station, &system, &(policy::service_fee() + 1.0)]).await.unwrap();
    let target = clone_dao::create_on_ship(&db, owner, carrier.ship).await.unwrap();
    // A real dormant implant on the ship clone: it must become the active
    // brain implant, with its slot and override, after the jump.
    let implant = sde.types.iter().find(|ty| ty.category_id == Some(CATEGORY_IMPLANT)
        && ty.attribute(infinity_core::consts::dogma::ATTR_IMPLANTNESS).is_some_and(|slot| slot > 0.0 && slot.fract() == 0.0))
        .expect("implant with a brain slot");
    let slot = implant.attribute(infinity_core::consts::dogma::ATTR_IMPLANTNESS).unwrap() as i32;
    let item = transfers::insert(&db, implant.type_id, owner, owner, FLAG_IMPLANT, 1).await.unwrap();
    db.execute("UPDATE game.items SET singleton=true, brain_slot=$2, jump_clone_id=$3 WHERE item_id=$1",
        &[&item, &slot, &target.clone_id]).await.unwrap();
    // An implant already in the active brain that does not follow jump clones
    // must be parked into the source clone the jump creates.
    let parked_item = transfers::insert(&db, implant.type_id, owner, owner, FLAG_IMPLANT, 1).await.unwrap();
    db.execute("UPDATE game.items SET singleton=true, brain_slot=$2 WHERE item_id=$1",
        &[&parked_item, &(slot + 1)]).await.unwrap();
    let (_binding, _notices, _sender) = go_online(&world, owner, capsule, Some(station), None);
    let fences = online::capture_online_fences(&world, &[owner]).await;
    let id = Identity { char_id: owner, ship_id: Some(capsule), corp_id: 0, station_id: Some(station), system_id: Some(system) };
    let landing = world.with(system, move |s| s.admit_clone_landing(carrier.ship, 5_000.0)).await.flatten().unwrap();
    // Captured at the production boundary: the original docked session and the
    // live destination actor, retained through the commit and the publication.
    let session = world.online_session(owner).expect("the jumper has a docked session");
    let admitted = crate::space::system::boarding::transitions::arrival::Admission::capture(&world, system, session, 1).unwrap();
    let result = db.transaction(|tx, outbox: &mut Outbox<CloneEffect>| {
        let (sde, fences, landing) = (sde.clone(), fences.clone(), landing);
        Box::pin(async move { transition::jump_to_ship_tx(tx, outbox, &sde, &fences, &id, target.clone_id, policy::service_fee(), false, filetime_now(), landing).await })
    }, |result, _| async move { Ok(result) }).await.unwrap();
    let arrival = clone_dao::current_arrival(&db, owner).await.unwrap().unwrap();
    assert!(matches!(arrival.kind, infinity_storage::dao::characters::clones::ArrivalKind::Vat { target_clone_id } if target_clone_id == target.clone_id));
    assert_eq!((arrival.capsule_id, arrival.carrier_ship_id), (result.capsule, carrier.ship));
    assert!(clone_dao::clones(&db, owner).await.unwrap().iter().all(|row| row.clone_id != target.clone_id));
    assert_eq!(result.station, None);
    assert_eq!(landing.landing_meters, 5_000.0);
    assert!(landing.position[0] > 5_000.0, "the capsule lands beside the carrier, not on it");
    // Implant custody moved from the dormant clone to the active brain.
    let active = brain::get(&db, owner, item).await.unwrap().expect("implant is active after the jump");
    assert_eq!((active.item_id, active.slot), (item, Some(slot)));
    assert!(infinity_storage::dao::items::clones::list(&db, owner, target.clone_id).await.unwrap().is_empty());
    // The active implant that does not follow jump clones left the brain and
    // waits in the source clone the jump created.
    assert!(brain::get(&db, owner, parked_item).await.unwrap().is_none(), "an active non-following implant leaves the brain");
    let source = clone_dao::clones(&db, owner).await.unwrap().into_iter()
        .find(|row| row.location_id == station).expect("the jump creates the source clone");
    assert!(infinity_storage::dao::items::clones::list(&db, owner, source.clone_id).await.unwrap().iter().any(|row| row.item_id == parked_item));

    // Publication uses the admission captured before the transaction and the
    // exact committed receipt, after the session change the RPC applies.
    let prepared = result.prepared.expect("the transition prepared the capsule");
    online_session_after_jump(&world, owner, arrival.capsule_id, system);
    crate::space::system::boarding::transitions::arrival::publish(&world, &arrival, prepared, owner, admitted.clone()).await.unwrap();
    assert_eq!(world.with(system, move |s| s.pilot_ball(owner).map(|b| b.id)).await.unwrap(), Some(arrival.capsule_id));
    // A receipt whose registry session no longer matches is refused, not
    // patched on; the same pre-transaction admission is retained for the check.
    let other = OnlineSession { ship_id: Some(carrier.ship), ..world.online_session(owner).unwrap() };
    world.set_online_session(owner, Some(other));
    assert!(crate::space::system::boarding::transitions::arrival::publish(&world, &arrival, prepared_capsule(&db, &sde, &arrival, owner).await, owner, admitted).await.is_err());

    let source_id = source.clone_id;
    let market = infinity_economy::market::lock().await;
    db.transaction(|tx, outbox: &mut Outbox<CloneEffect>| {
        let sde = sde.clone();
        Box::pin(async move { super::super::lifecycle::destroy_tx(tx, outbox, &sde, &id, source_id).await })
    }, |(), _| async move { Ok(()) }).await.unwrap();
    drop(market);
    cleanup_ship(&db, Some(&world), carrier).await.unwrap();
    fixture::cleanup(&db, jumper).await.unwrap();
}

/// The capsule the business transaction prepared, rebuilt only to drive the
/// refusal case; the success case uses the transition's own object.
async fn prepared_capsule(db: &crate::db::Db, sde: &std::sync::Arc<infinity_sde::Sde>, arrival: &clone_dao::ArrivalRow, owner: i64)
    -> crate::services::ship::balls::PreparedShip {
    let row = infinity_storage::dao::items::space_ships::FreeShip { item_id: arrival.capsule_id, type_id: TYPE_CAPSULE, owner_id: owner, corporation_id: 0, alliance_id: -1, pos: [arrival.x, arrival.y, arrival.z] };
    crate::services::ship::balls::piloted(db, sde.clone(), &row, owner, 0.0).await.unwrap()
}

/// Apply the jump's session change the way the RPC does, so the publication's
/// expected session matches the registry.
fn online_session_after_jump(world: &World, character: i64, capsule: i64, system: i64) -> OnlineSession {
    let mut session = world.online_session(character).expect("live session");
    session.ship_id = Some(capsule);
    session.station_id = None;
    session.system_id = Some(system);
    world.set_online_session(character, Some(session.clone()));
    session
}

pub(super) struct Offered {
    pub offerer: fixture::ShipFixture,
    pub guest: fixture::ShipFixture,
    pub client: crate::client::Client,
    pub offerer_sender: crate::space::NotifyTx,
    pub guest_notices: Notices,
    pub notices: Notices,
}

pub(super) async fn offer_installation(db: &crate::db::Db, world: &std::sync::Arc<World>, sde: &std::sync::Arc<infinity_sde::Sde>, system: i64) -> Offered {
    publish_vat_policy(db, world, None).await;
    let (offerer, _module, _binding, notices, offerer_sender, _facts) = fitted_host(db, world, sde, system, 0.0).await;
    let mut guest = None;
    let mut result = None;
    let scenario = crate::tests::catch_scenario(async {
        guest = Some(create_ship(db, ship_type(sde), ShipLocation::Space { system }, &[]).await.unwrap());
        let guest = guest.as_ref().unwrap();
        let cfg = std::sync::Arc::new(infinity_config::Config::default());
        let login = crate::handshake::Login { user_id: guest.character, user_name: format!("clone-{}", guest.character), role: 0, client_id: guest.character, session_id: guest.character, language_id: "EN".into() };
        let (_listener, _peer, mut client) = crate::services::tests::connected_client(db.clone(), std::sync::Arc::clone(sde), std::sync::Arc::clone(world), cfg, login).await;
        let (guest_sender, guest_notices) = tokio::sync::mpsc::unbounded_channel();
        client.notify_tx = guest_sender.clone();
        let session = OnlineSession { corp_account_key: None,
            character_id: guest.character, user_id: Some(guest.character), session_id: client.session.sid, ship_id: Some(guest.ship), station_id: None,
            system_id: Some(system), corporation_id: None, alliance_id: None, faction_id: None, fleet_id: None, role: 0, corporation_role: 0,
        };
        client.session.apply(vec![
            ("charid", Value::Int(session.character_id)), ("userid", Value::Int(guest.character)), ("shipid", Value::Int(guest.ship)),
            ("stationid", Value::None), ("solarsystemid", Value::Int(system)), ("solarsystemid2", Value::Int(system)), ("role", Value::Int(0)),
        ]);
        let (binding, _sender) = go_online_sender(world, &session, client.notify_tx.clone());
        client.binding = Some(binding);
        admit_hull(world, db, system, guest.character, guest.ship, ship_type(sde), 100.0).await;
        db.execute("INSERT INTO game.item_attributes (item_id, attribute_id, value) VALUES ($1,$2,$3)", &[&offerer.ship, &ATTR_MAX_JUMP_CLONES, &8.0]).await.unwrap();
        db.execute("INSERT INTO game.skills (character_id, type_id, level, skill_points) VALUES ($1,$2,5,0)", &[&guest.character, &SKILL_INFOMORPH_PSYCHOLOGY]).await.unwrap();
        let fee = crate::lua::content_policy("ship_clone_bays").unwrap().clone_bays().unwrap().installation_fee();
        db.execute("UPDATE game.characters SET balance=$2::float8::numeric WHERE character_id=$1", &[&guest.character, &(fee.wire_isk() + 1.0)]).await.unwrap();
        offer(world, offerer.character, guest.character).await.expect("a real nearby guest is offered");
        result = Some((client, guest_notices));
    }).await;
    if let Err(panic) = scenario {
        if let Some(guest) = guest { cleanup_ship(db, Some(world), guest).await.unwrap(); }
        cleanup_ship(db, Some(world), offerer).await.unwrap();
        std::panic::resume_unwind(panic);
    }
    let (client, guest_notices) = result.unwrap();
    Offered { offerer, guest: guest.unwrap(), client, offerer_sender, guest_notices, notices }
}
/// Destroy only this guest's ship clones on the selected carrier.
pub(super) async fn cleanup_carried_offers(db: &crate::db::Db, guest: i64, carrier: i64) {
    let owned: Vec<i64> = clone_dao::clones(db, guest).await.unwrap().into_iter()
        .filter(|row| row.kind == clone_dao::CloneLocation::Ship && row.location_id == carrier)
        .map(|row| row.clone_id).collect();
    if !owned.is_empty() {
        db.transaction(|tx, outbox: &mut crate::db::outbox::Outbox<()>| {
            let owned = owned.clone();
            Box::pin(async move {
                clone_dao::lock_character(tx, guest).await.unwrap().expect("guest");
                let locked = clone_dao::lock_clones(tx, guest).await.unwrap();
                infinity_storage::dao::items::clones::lock(tx, guest).await.unwrap();
                for clone_id in &owned {
                    let current = locked.iter().find(|item| item.clone_id == *clone_id).expect("locked clone");
                    assert_eq!((current.owner_id, current.kind, current.location_id), (guest, clone_dao::CloneLocation::Ship, carrier));
                    super::super::lifecycle::destroy_clone_and_implants_tx(tx, outbox, guest, current).await.unwrap();
                }
                Ok::<_, infinity_service::call::CallError>(())
            })
        }, |(), _| async move { Ok(()) }).await.unwrap();
    }
}

/// Destroy this guest's clones on this carrier, then both fixtures.
pub(super) async fn cleanup_offered(db: &crate::db::Db, world: &std::sync::Arc<World>, offered: Offered) {
    cleanup_carried_offers(db, offered.guest.character, offered.offerer.ship).await;
    cleanup_ship(db, Some(world), offered.guest).await.unwrap();
    cleanup_ship(db, Some(world), offered.offerer).await.unwrap();
}


pub(super) fn accept_request(offered: &Offered) -> ownership::AcceptRequest {
    let expected = OnlineSession::from_session(&offered.client.session).expect("the guest session is complete");
    ownership::AcceptRequest { expected, sender: offered.client.notify_tx.clone() }
}

pub(super) async fn call_clone(offered: &mut Offered, method: &str) -> infinity_service::call::CallResult {
    let system = offered.client.session.int("solarsystemid").expect("the guest is in space");
    let params = Value::tuple([Value::Int(system), Value::Int(infinity_core::consts::GROUP_SOLAR_SYSTEM)]);
    let kwargs = Value::Dict(vec![]);
    let call = infinity_service::call::Call { request: None, service: "jumpCloneSvc", method, args: &[], kwargs: &kwargs, bound: true, bind_params: Some(&params) };
    crate::services::clones::dispatch(&mut offered.client, &call).await.expect("the clone service owns this call")
}

#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL pointing to an initialized dedicated database with SDE"]
async fn missing_invitation_refuses_without_leaving_an_owner() {
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = crate::tests::shared_sde(&db).await;
    let system = sde.map.systems().next().map(|system| system.solar_system_id).expect("SDE solar system");
    let world = World::new(db.clone(), sde.clone(), 1);
    let offered = offer_installation(&db, &world, &sde, system).await;
    let guest = offered.guest.character;
    assert!(world.with(system, move |actor| actor.cancel_clone_installation(guest)).await.unwrap());
    let refused = ownership::accept(Arc::clone(&world), db.clone(), Arc::clone(&sde), accept_request(&offered), filetime_now()).await;
    assert!(refused.is_err(), "a cancelled invitation is refused");
    assert_eq!(ownership::resume_guest(&world, guest).await, ownership::ResumeResult::Absent);
    assert!(clone_dao::clones(&db, guest).await.unwrap().is_empty());
    cleanup_offered(&db, &world, offered).await;
}

