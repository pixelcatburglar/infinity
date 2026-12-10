//! Private lifecycle, bounded historical clocks and safe expiry of an occupied instance.
use super::{Fixture, initial, navigation, events::Events};
use super::super::{session, combat as fitting, resources, service, mto_capture::Capture};
use infinity_storage::dao::{mercenary_den_activities as dao, dungeon_instances as instances};
use infinity_core::{consts::FILETIME_SECOND, time::filetime_now};
use infinity_service::identity::Identity;
use serde_json::json;

pub(super) async fn run(f: &Fixture) {
    let policy = crate::lua::current_mercenary_activities().unwrap();
    assert_eq!((policy.generation_seconds, policy.expiry_seconds, policy.capacity), (72*3600, 96*3600, 3));
    let (mut c, _peer, mut traffic) = session::connect(f, 0).await;
    let (mut stranger, _other_peer, _other_traffic) = session::connect(f, 1).await;
    initial::omega(f).await;
    let _loadout = fitting::repair_ship(f, &mut c).await;
    let mut stream = crate::gateway::tests::notice_stream(&f.resources.world, [9;16], f.ids.characters[0], 4096);
    let full = initial::prepare(f, &[0, 1], (0, 0, 0), 70, 0, &[]).await;
    let generated = initial::prepare(f, &[], (0, 0, 0), policy.expiry_seconds, 1000, &[full.den.system_id]).await;
    let gateway = initial::gateway(f);
    let mut capture = Capture::new("lifecycle");
    let mut events = Events::default();
    let owner = Identity::from_session(&c.session);
    let before = std::time::Instant::now();
    let (full_rows, full_next) = service::activities::for_den(resources(f), owner, full.den.item_id).await.unwrap();
    assert_eq!(full_rows.len(), 2, "72h spacing and a 96h lifetime retain two legitimate concurrent offers");
    let (born, next) = service::activities::for_den(resources(f), owner, generated.den.item_id).await.unwrap();
    assert!(before.elapsed() < std::time::Duration::from_secs(5), "historical catch-up is bounded, not one job per missed period");
    assert_eq!(born.len(), 2, "only the last two 72h offers remain inside the 96h lifetime");
    assert!(next > filetime_now() && full_next > filetime_now());
    let clock = dao::clock(&f.resources.db, generated.den.item_id, 0).await.unwrap();
    assert_eq!(clock.ordinal, 1000);
    assert_eq!(clock.next_at, next);
    for activity in born {
        let row = dao::get(&f.resources.db, &infinity_content::uuid_text::format(&activity.id)).await.unwrap().unwrap();
        assert_eq!(row.expires_at - row.generated_at, policy.expiry_seconds * FILETIME_SECOND);
        let expected = initial::activity_expected(f, &row).await;
        events.notice("Added", &activity.id, json!({"solar_system_id": row.system_id, "activity": expected}));
    }
    // GetAll groups by den then UUID, matching the persisted private read order.
    let mut full_expected = Vec::new();
    for row in dao::list(&f.resources.db, full.den.item_id).await.unwrap() { full_expected.push(initial::activity_expected(f, &row).await); }
    let mut born_expected = Vec::new();
    for row in dao::list(&f.resources.db, generated.den.item_id).await.unwrap() { born_expected.push(initial::activity_expected(f, &row).await); }
    let expected_all: Vec<_> = full_expected.iter().chain(&born_expected).cloned().collect();
    capture.response(&gateway, initial::request("GetAll", None, None), f.ids.account, f.ids.characters[0],
        "all-private", 200, json!(expected_all)).await;
    capture.response(&gateway, initial::request("GetCapacity", None, None), f.ids.account, f.ids.characters[0],
        "capacity", 200, json!(3)).await;
    // Reuse the independent timestamp projection with a clock-only saved row.
    let mut clock_view = full.offers[0].clone(); clock_view.expires_at = full_next;
    let iso = initial::activity_expected(f, &clock_view).await["expiry"].clone();
    capture.response(&gateway, initial::request("GetForMercenaryDen", Some(full.den.item_id), None), f.ids.account, f.ids.characters[0],
        "for-den", 200, json!({"activities": full_expected, "next_generation_at": iso})).await;
    capture.response(&gateway, initial::request("GetForMercenaryDen", Some(full.den.item_id), None), f.ids.account, f.ids.characters[1],
        "private-den", 404, json!({"exception": "UnknownMercenaryDen"})).await;
    let id = initial::uuid(&full.offers[0]);
    capture.response(&gateway, initial::request("Start", None, Some(&id)), f.ids.account, f.ids.characters[1],
        "private-start", 404, json!({"exception": "UnknownActivity"})).await;
    capture.response(&gateway, initial::request("Start", None, Some(&[1;16])), f.ids.account, f.ids.characters[0],
        "unknown-start", 404, json!({"exception": "UnknownActivity"})).await;
    capture.response(&gateway, initial::request("Start", None, Some(&[1;15])), f.ids.account, f.ids.characters[0],
        "malformed-start", 400, json!({"exception": "GenericError"})).await;
    capture.response(&gateway, initial::request("Start", None, Some(&id)), f.ids.account, f.ids.characters[0],
        "wrong-system-start", 403, json!({"exception": "ActivityValidationFailed"})).await;
    let system = full.den.system_id;
    let parent = &full.site.parent;
    session::place(f, &mut c, system, [parent.x + 100_000.0, parent.y, parent.z]).await;
    let mut started = full.offers[0].clone(); started.started_at = Some(filetime_now()); started.status = "started".into();
    let expected = initial::activity_expected(f, &started).await;
    events.notice("Started", &id, json!({"activity": expected}));
    capture.response(&gateway, initial::request("Start", None, Some(&id)), f.ids.account, f.ids.characters[0],
        "real-start", 200, expected).await;
    let instance = instances::get(&f.resources.db, &started.id).await.unwrap().unwrap();
    assert_eq!(instance.activity_id, started.id);
    assert_eq!(instance.expires_at, started.expires_at, "Start cannot renew the offered+96h deadline");
    capture.response(&gateway, initial::request("Start", None, Some(&id)), f.ids.account, f.ids.characters[0],
        "duplicate-start", 409, json!({"exception": "ActivityAlreadyStarted"})).await;
    assert_eq!(instances::for_system(&f.resources.db, system).await.unwrap().len(), 1);
    navigation::expect(f, &instance, &mut events).await;
    navigation::enter(f, &mut c, &instance, &mut capture, "occupied-expiry", true).await;
    for row in &full.offers { events.notice("Removed", &initial::uuid(row), json!({"den_id": row.den_id, "activity_id": row.id})); }
    let remaining = (started.expires_at - filetime_now()).max(0);
    assert!(f.resources.world.after(system, infinity_core::time::ms_from_filetime_ticks(remaining) as u64 + 100).await);
    let identity = Identity::from_session(&c.session);
    let (rows, _) = service::activities::for_den(resources(f), identity, full.den.item_id).await.unwrap();
    assert_eq!(rows.len(), 1, "expiry releases only the first 96h offer, not its younger sibling");
    assert_eq!(dao::get(&f.resources.db, &started.id).await.unwrap().unwrap().status, "expired");
    let expired = instances::get(&f.resources.db, &started.id).await.unwrap().unwrap();
    crate::services::exploration::dungeons::instances::publish_expired(&f.resources.world, expired).await.unwrap();
    let ship = c.session.int("shipid").unwrap();
    assert!(f.resources.world.ball(system, ship).await.is_some());
    navigation::exit(f, &mut c, &instance).await;
    let item = infinity_storage::dao::items::loading::load_items(&f.resources.db,
        infinity_storage::dao::items::loading::ItemQuery::Id(ship)).await.unwrap().pop().unwrap();
    assert_eq!((item.owner_id, item.quantity), (f.ids.characters[0], 1));
    events.drain(&mut capture, &mut stream.rx, &mut traffic);
    capture.save();
    for name in ["Added", "Started", "Removed"] { assert!(events.seen.contains(&format!("eve_public.sovereignty.mercenaryden.activity.api.{name}Notice")), "missing {name}; received {:?}", events.seen); }
    assert!(events.seen.contains("OnEnteringDungeonRoom"));
    c.leave_world().await.unwrap(); stranger.leave_world().await.unwrap();
}
