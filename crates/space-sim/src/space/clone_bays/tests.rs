use std::sync::{Arc, atomic::{AtomicBool, Ordering}};

use super::*;
use crate::services::tests::fixture;
use crate::space::{Ball, WarpState, World, MODE_STOP};

fn placed(id: i64, owner: i64, type_id: i32, x: f64) -> Ball {
    Ball { id, type_id, owner_id: owner, corp_id: 1, alliance_id: -1, char_id: Some(owner), signature_radius: Some(1.0), mode: MODE_STOP,
        radius: 50.0, mass: 1e6, max_vel: 100.0, agility: 1.0, speed_fraction: 0.0, pos: [x, 0.0, 0.0], vel: [0.0; 3], goto: [0.0; 3],
        old_pos: [x, 0.0, 0.0], old_vel: [0.0; 3], segment_acceleration: None, follow_id: 0, follow_range: 0.0, free: true, global: false,
        interactive: true, massive: true, warp: WarpState::default(), last_ms: 0, interpolation_anchor_ms: 0, effect_stamp: 0, cloak: 0,
        cloak_until: 0, health: [1.0; 3], launcher: 0, slim: Vec::new() }
}

/// The current shipped vat policy, admitted inside the actor turn.
fn admission() -> OwnedAdmission {
    let pin = crate::lua::content_policy("ship_clone_bays").expect("published vat policy");
    crate::lua::admit_content(&pin).expect("current vat admission")
}

fn facts() -> FacilityFacts { FacilityFacts { capacity: 1.0, range_m: 1_000.0, online: true, active: true } }

#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL with SDE and the published ship_clone_bays package; initializes the Lua host once per process"]
async fn actor_invitations_keep_accepted_authority_and_fence_stale_handles() {
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let world = World::new(db.clone(), crate::sde::load(&db).await.unwrap().into(), 8);
    let root = std::env::temp_dir().join(format!("vat-actor-{}", crate::handshake::random_u64()));
    std::fs::create_dir_all(root.join("content/ship_clone_bays/data")).unwrap();
    for (target, source) in [
        ("ship_clone_bays.lua", include_str!("../../../lua/ship_clone_bays.lua")),
        ("content/ship_clone_bays/policy.lua", include_str!("../../../lua/content/ship_clone_bays/policy.lua")),
        ("content/ship_clone_bays/data/policy.json", include_str!("../../../lua/content/ship_clone_bays/data/policy.json")),
        ("content/ship_clone_bays/messages.lua", include_str!("../../../lua/content/ship_clone_bays/messages.lua")),
    ] { std::fs::write(root.join(target), source).unwrap(); }
    fixture::install_required_killmark_content(&root);
    let mut config = infinity_config::Config::default();
    config.lua.scripts_dir = root.to_string_lossy().into_owned();
    crate::lua::initialize_content(&config.lua, &db, world.sde()).await.unwrap();
    crate::lua::start(&config, &db, world.sde(), &world, &crate::chat::Hub::new("vat", db.clone(), world.clone())).await.unwrap();
    let host = fixture::create(&db).await.unwrap();
    let guest = fixture::create(&db).await.unwrap();
    let (host_tx, _host_rx) = tokio::sync::mpsc::unbounded_channel();
    let (guest_tx, mut guest_rx) = tokio::sync::mpsc::unbounded_channel();
    world.register_pilot(host.character, host_tx.clone());
    world.register_pilot(guest.character, guest_tx.clone());
    let _host_binding = world.bind_pilot(host.character, host_tx, None, None).unwrap();
    let _guest_binding = world.bind_pilot(guest.character, guest_tx, None, None).unwrap();
    let ship_type = world.sde().types.iter().find(|ty| ty.category_id == Some(CATEGORY_SHIP)).unwrap().type_id;
    let system = world.sde().map.systems().next().map(|system| system.solar_system_id).expect("SDE solar system");
    let (host_ball, guest_ball) = (host.character, guest.character);
    world.system(system).await.unwrap();
    let accepted = Arc::new(AtomicBool::new(false));
    let announced = accepted.clone();
    world.with(system, move |system| {
        system.insert(placed(host_ball, host_ball, ship_type, 0.0));
        system.insert(placed(guest_ball, guest_ball, ship_type, 100.0));
        assert!(system.publish_clone_vat(host_ball, 100, announced, facts()));
    }).await.unwrap();

    // Cancel first removes the offer and emits one terminal notice; the client
    // repeating Cancel gets no second one, and no claim can follow.
    let (first, second) = world.with(system, move |system| {
        assert!(system.offer_clone_installation(host_ball, guest_ball, admission()).is_ok());
        let first = system.cancel_clone_installation(guest_ball);
        (first, system.cancel_clone_installation(guest_ball))
    }).await.unwrap();
    assert!(first && !second);
    let mut notices = 0;
    while guest_rx.try_recv().is_ok() { notices += 1; }
    assert_eq!(notices, 2, "one offer notice and exactly one terminal cancellation");
    assert!(world.with(system, move |system| system.claim_clone_installation(guest_ball).is_err()).await.unwrap());

    // Claim first resists cancel. A known rollback keeps the authority stamp,
    // so the re-offered participation claims a new one and the previous handle
    // can no longer settle it.
    let deadline = world.with(system, move |system| {
        let quote = match system.offer_clone_installation(host_ball, guest_ball, admission()) { Ok(quote) => quote, Err(_) => panic!("offer refused") };
        let claim = system.claim_clone_installation(guest_ball).unwrap();
        let (identity, stamp) = (claim.identity(), claim.stamp);
        assert!(!system.cancel_clone_installation(guest_ball));
        assert!(system.settle_clone_installation(claim, Settlement::KnownRollback).is_ok());
        assert!(system.pinned_clone_quote(guest_ball).is_some(), "rollback keeps the offered participation");
        let successor = system.claim_clone_installation(guest_ball).unwrap();
        let stale = InstallationClaim { system: system.id, actor: Arc::clone(&successor.actor), identity, quote: successor.quote().clone(), admission: Arc::clone(&successor.admission), stamp };
        assert!(system.settle_clone_installation(stale, Settlement::Committed).is_err(), "a pre-rollback handle never settles its successor");
        assert!(system.settle_clone_installation(successor, Settlement::KnownRollback).is_ok());
        quote.deadline_ms()
    }).await.unwrap();

    // The offered participation cannot be claimed at its absolute deadline.
    assert!(world.with(system, move |system| { system.ms = deadline; system.claim_clone_installation(guest_ball).is_err() }).await.unwrap());

    // A claim accepted before the deadline is held while the clock advances.
    // Its known rollback after the deadline cancels once instead of reopening.
    let (terminal, refused) = world.with(system, move |system| {
        let quote = match system.offer_clone_installation(host_ball, guest_ball, admission()) { Ok(quote) => quote, Err(_) => panic!("offer refused") };
        let claim = system.claim_clone_installation(guest_ball).unwrap();
        system.ms = quote.deadline_ms();
        assert!(system.settle_clone_installation(claim, Settlement::KnownRollback).is_ok());
        (system.pinned_clone_quote(guest_ball).is_none() && system.clone_installation_admission(guest_ball).is_none(),
         system.claim_clone_installation(guest_ball).is_err())
    }).await.unwrap();
    assert!(terminal && refused);

    // Committed is the only successful terminal, and it releases both keys.
    let (committed, retained, original) = world.with(system, move |system| {
        match system.offer_clone_installation(host_ball, guest_ball, admission()) { Ok(_) => (), Err(_) => panic!("offer refused") }
        let retained = system.clone_installation_admission(guest_ball).expect("the offered admission");
        let original = system.pinned_clone_quote(guest_ball).expect("the offered quote").policy().clone();
        let claim = system.claim_clone_installation(guest_ball).unwrap();
        let committed = system.settle_clone_installation(claim, Settlement::Committed).is_ok()
            && system.pinned_clone_quote(guest_ball).is_none()
            && system.clone_installation_admission(guest_ball).is_none();
        (committed, retained, original)
    }).await.unwrap();
    assert!(committed);
    assert!(retained.policy().same_package(&original), "the owned admission keeps the original package after the actor removes it");

    // A handle minted by another actor incarnation can never settle this one.
    // The original claim still settles after that refusal.
    let fenced = world.with(system, move |system| {
        match system.offer_clone_installation(host_ball, guest_ball, admission()) { Ok(_) => (), Err(_) => panic!("offer refused") }
        let claim = system.claim_clone_installation(guest_ball).unwrap();
        let foreign = InstallationClaim { system: claim.system, actor: Arc::new(tokio::sync::Mutex::new(())), identity: claim.identity(), quote: claim.quote().clone(), admission: Arc::clone(&claim.admission), stamp: claim.stamp };
        assert!(system.settle_clone_installation(foreign, Settlement::Committed).is_err(), "an earlier actor incarnation never settles this one");
        system.settle_clone_installation(claim, Settlement::Committed).is_ok()
    }).await.unwrap();
    assert!(fenced);

    // A real target departure invalidates a still-pending offer.
    let departed = world.with(system, move |system| {
        match system.offer_clone_installation(host_ball, guest_ball, admission()) { Ok(_) => (), Err(_) => panic!("offer refused") }
        let removed = system.remove_ball(guest_ball).is_some();
        removed && system.pinned_clone_quote(guest_ball).is_none()
    }).await.unwrap();
    assert!(departed);

    // A Deactivate request alone keeps the accepted facility: authority ends
    // with the actual retirement, and an old generation cannot retire a
    // replacement activation.
    let (request_keeps, actual_retires, replacement_fenced) = world.with(system, move |system| {
        accepted.store(true, Ordering::Relaxed);
        let request_keeps = system.admit_clone_landing(host_ball, 0.0).is_some();
        let actual_retires = system.retire_clone_vat_generation(host_ball, 100, &accepted)
            && system.admit_clone_landing(host_ball, 0.0).is_none();
        let replacement = Arc::new(AtomicBool::new(false));
        let republished = system.publish_clone_vat(host_ball, 100, replacement.clone(), facts());
        let fenced = !system.retire_clone_vat_generation(host_ball, 100, &accepted)
            && system.admit_clone_landing(host_ball, 0.0).is_some();
        let retired = system.retire_clone_vat_generation(host_ball, 100, &replacement)
            && system.admit_clone_landing(host_ball, 0.0).is_none();
        (request_keeps, actual_retires, republished && fenced && retired)
    }).await.unwrap();
    assert!(request_keeps, "a stop request alone keeps the facility");
    assert!(actual_retires, "the actual retirement removes the facility");
    assert!(replacement_fenced, "an old generation never retires its replacement");

    world.unregister_pilot_generation(host.character, None);
    world.unregister_pilot_generation(guest.character, None);
    fixture::cleanup(&db, host).await.unwrap();
    fixture::cleanup(&db, guest).await.unwrap();
    std::fs::remove_dir_all(&root).ok();
}
