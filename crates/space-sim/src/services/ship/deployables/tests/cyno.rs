//! Real cargo launches, timed activation, client discovery and no-retrieval
//! refusals for both published beacons. Uses actual component delays, not DB
//! timestamp manipulation; generic deployable tests own expiry persistence.
use super::*;
use infinity_sde::space_components::cyno::{TYPE_MOBILE_CYNOSURAL_BEACON, TYPE_COVERT_MOBILE_CYNOSURAL_BEACON};
use infinity_core::consts::dogma::{ATTR_REQUIRED_SKILLS, ATTR_REQUIRED_SKILL_LEVELS};

async fn start_beacon_content_host() {
    start_content_host().await;
    let policy = crate::lua::content_policy(crate::lua::content::fields_deployables::NAMESPACE).unwrap();
    assert_eq!(policy.version(), "7-mobile-inhibitors", "cynosural scenarios require the newly registered content package");
    let definitions = policy.fields_deployables().expect("compiled fields-deployables policy");
    assert!(definitions.cyno(TYPE_MOBILE_CYNOSURAL_BEACON));
    assert!(definitions.cyno(TYPE_COVERT_MOBILE_CYNOSURAL_BEACON));
}

/// Preserve the native assertion while reporting the real source and admission
/// facts on failure. No diagnostic query runs on a successful launch.
async fn native_beacon_drop(f: &mut Fixture, source: i64) -> i64 {
    let mut launched = None;
    let result = crate::tests::catch_scenario(async {
        launched = Some(crate::services::tests::fixture::native_drop_item(&mut f.client, f.system, source).await);
    }).await;
    let failure = match result { Ok(()) => return launched.expect("native Drop returned an item"), Err(failure) => failure };
    let original = failure.downcast_ref::<String>().map(String::as_str)
        .or_else(|| failure.downcast_ref::<&str>().copied()).unwrap_or("native Drop panic");
    let item = load_items(&f.db, ItemQuery::Id(source)).await.unwrap().into_iter().next();
    let source_facts = item.as_ref().map(|item| (item.type_id, item.owner_id, item.location_id, item.flag_id, item.quantity, item.singleton));
    let current = infinity_storage::dao::characters::ship::current(&f.db, f.owner).await.unwrap();
    let current_facts = current.map(|current| (current.ship, current.system, current.station, current.corporation));
    let identity = infinity_service::identity::Identity::from_session(&f.client.session);
    let map = f.sde.map.system(f.system).map(|system| (system.solar_system_id, system.region_id, system.security));
    let actor = f.world.with(f.system, {
        let ship = f.ship;
        move |s| s.sampled_ball(ship).map(|ball| (ball.mode, ball.cloak, ball.pos))
    }).await.flatten();
    let levels: Vec<_> = infinity_storage::dao::skills::levels::levels(&f.db, f.owner).await.unwrap()
        .into_iter().map(|row| (row.type_id, row.level)).collect();
    let type_id = item.as_ref().map(|item| item.type_id).expect("failed launch source must still exist");
    let definition = f.sde.space_components.cyno(type_id).expect("failed launch beacon profile");
    let admission = super::super::cyno::admit(&f.db, &f.world, &f.sde, &identity, type_id, definition).await.map(|(_, position)| position);
    panic!("{original}; source={source_facts:?}; current={current_facts:?}; identity=({:?},{:?},{}); map={map:?}; actor={actor:?}; online={:?}; levels={levels:?}; admission={admission:?}",
        identity.ship_id, identity.system_id, identity.corp_id, f.world.online_session(f.owner));
}

async fn fleet(client: &mut crate::client::Client) -> i64 {
    let none = Value::None;
    let create = Call { request: None, service: "fleetObjectHandler", method: "CreateFleet", args: &[], kwargs: &none, bound: false, bind_params: None };
    crate::services::fleets::dispatch(client, &create).await.unwrap().unwrap();
    let id = client.bound.values().filter_map(|(service, value)| (service == "fleetObjectHandler").then(|| value.as_int()).flatten()).max().unwrap();
    let bound = Value::Int(id);
    let init = Call { method: "Init", bound: true, bind_params: Some(&bound), ..create };
    crate::services::fleets::dispatch(client, &init).await.unwrap().unwrap();
    assert_eq!(client.session.int("fleetid"), Some(id));
    id
}

pub(super) async fn stock(f: &Fixture, type_id: i32) -> i64 {
    let ty = f.sde.types.get(type_id).unwrap();
    for (&skill, level) in ATTR_REQUIRED_SKILLS.iter().zip(ATTR_REQUIRED_SKILL_LEVELS) {
        if let (Some(skill), Some(level)) = (ty.attribute(skill), ty.attribute(level)) {
            f.db.execute("INSERT INTO game.skills (character_id,type_id,level,skill_points) VALUES ($1,$2,$3,0) ON CONFLICT (character_id,type_id) DO UPDATE SET level=GREATEST(game.skills.level,EXCLUDED.level)",
                &[&f.owner, &(skill as i32), &(level as i32)]).await.unwrap();
        }
    }
    f.db.query_one("INSERT INTO game.items (type_id,owner_id,location_id,flag_id,quantity,singleton) VALUES ($1,$2,$3,$4,2,false) RETURNING item_id",
        &[&type_id, &f.owner, &f.ship, &FLAG_CARGO]).await.unwrap().get("item_id")
}

async fn drop_refuses(f: &mut Fixture, source: i64) {
    let before = row(&f.db, source).await;
    let bind = Value::tuple([Value::Int(f.system), Value::Int(i64::from(GROUP_SOLAR_SYSTEM))]);
    let args = [Value::list([Value::tuple([Value::Int(source), Value::Int(1)])]), Value::None, Value::Int(0)];
    let call = Call { request: None, service: "ship", method: "Drop", args: &args, kwargs: &Value::None, bound: true, bind_params: Some(&bind) };
    let answer = ship::dispatch(&mut f.client, &call).await.unwrap();
    // Drop reports a per-source UserError in its result, rather than failing the batch.
    assert!(answer.is_err() || answer.as_ref().is_ok_and(|value| match value {
        Value::Dict(rows) => rows.iter().all(|(_, value)| !matches!(value, Value::List(ids) if ids.iter().any(|id| id.as_int().is_some()))),
        _ => false,
    }));
    assert_eq!(row(&f.db, source).await, before);
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with real SDE; run this exact test in its own process"]
async fn published_beacons_launch_activate_discover_refuse_scoop_and_leave_fleet() {
    start_beacon_content_host().await;
    owned_case(|mut f, _, mobile| async move {
        crate::services::tests::fixture::park_clear_for_depot(&f.world, &f.sde, f.system, f.ship).await;
        let standard = stock(&f, TYPE_MOBILE_CYNOSURAL_BEACON).await;
        drop_refuses(&mut f, standard).await;
        let online = f.world.online_session(f.owner);
        let (tx, mut notifications) = tokio::sync::mpsc::unbounded_channel();
        f.client.notify_tx = tx.clone();
        f.world.register_pilot(f.owner, tx);
        f.world.set_online_session(f.owner, online);
        let fleet_id = fleet(&mut f.client).await;
        let mut deployed = Vec::new();
        for (type_id, source) in [(TYPE_MOBILE_CYNOSURAL_BEACON, standard), (TYPE_COVERT_MOBILE_CYNOSURAL_BEACON, stock(&f, TYPE_COVERT_MOBILE_CYNOSURAL_BEACON).await)] {
            let item = native_beacon_drop(&mut f, source).await;
            let state = state(&f.db, item).await;
            mobile.send((item, Some((state.deployment_id, 0)))).unwrap();
            assert_eq!(state.kind, crate::services::ship::deployables::KIND_CYNO);
            let profile = f.sde.space_components.cyno(type_id).unwrap();
            assert_eq!(state.phase_ready_at - state.deployed_at, profile.activate_seconds * infinity_core::consts::FILETIME_SECOND);
            assert_eq!(state.expires_at - state.deployed_at, profile.decay_seconds * infinity_core::consts::FILETIME_SECOND);
            assert_eq!(row(&f.db, source).await.4, 1);
            let before = row(&f.db, item).await;
            assert!(native_scoop(&mut f.client, f.system, item).await.is_err());
            assert_eq!(row(&f.db, item).await, before);
            drop_refuses(&mut f, source).await;
            deployed.push(item);
            let ship = f.ship;
            f.world.with(f.system, move |s| s.command(ship, |ball, _, _| { ball.pos[0] += 100_000.0; Vec::new() })).await.unwrap();
            f.world.after(f.system, 1_000).await;
        }
        let mut active = std::collections::BTreeSet::new();
        tokio::time::timeout(Duration::from_secs(140), async {
            while active.len() < deployed.len() {
                let (event, args) = notifications.recv().await.unwrap();
                if event == "OnFleetJumpBeaconDeployableChange" && args[4] == Value::Bool(true) {
                    assert_eq!(args[1], Value::Int(f.system));
                    assert_eq!(args[0], args[2]);
                    assert_eq!(args[3], Value::Int(f.owner));
                    active.insert(args[0].as_int().unwrap());
                }
            }
        }).await.expect("real component activation deadlines");
        assert_eq!(active, deployed.iter().copied().collect());
        let bind = Value::Int(fleet_id);
        let init = Call { request: None, service: "fleetObjectHandler", method: "GetInitState", args: &[], kwargs: &Value::None, bound: true, bind_params: Some(&bind) };
        crate::services::fleets::dispatch(&mut f.client, &init).await.unwrap().unwrap();
        let mut seeded = std::collections::BTreeSet::new();
        tokio::time::timeout(Duration::from_secs(5), async {
            while seeded.len() < deployed.len() {
                let (event, args) = notifications.recv().await.unwrap();
                if event == "OnFleetJumpBeaconDeployableChange" && args[4] == Value::Bool(true) {
                    seeded.insert(args[0].as_int().unwrap());
                }
            }
        }).await.unwrap();
        assert_eq!(seeded, active);
        let leave = Call { request: None, service: "fleetMgr", method: "ForceLeaveFleet", args: &[], kwargs: &Value::None, bound: false, bind_params: None };
        crate::services::fleets::dispatch(&mut f.client, &leave).await.unwrap().unwrap();
        let mut removed = std::collections::BTreeSet::new();
        while let Ok((event, args)) = notifications.try_recv() {
            if event == "OnFleetJumpBeaconDeployableChange" && args[4] == Value::Bool(false) { removed.insert(args[0].as_int().unwrap()); }
        }
        assert_eq!(removed, active);
        let next_fleet = fleet(&mut f.client).await;
        assert_ne!(next_fleet, fleet_id);
        let next_bind = Value::Int(next_fleet);
        let init = Call { bind_params: Some(&next_bind), ..init };
        crate::services::fleets::dispatch(&mut f.client, &init).await.unwrap().unwrap();
        while let Ok((event, _)) = notifications.try_recv() {
            assert_ne!(event, "OnFleetJumpBeaconDeployableChange", "the owner's new fleet must not inherit old beacons");
        }
        for item in deployed {
            assert_eq!(f.world.with(f.system, move |s| s.deployable(item).unwrap().current.phase).await.unwrap(), "active");
            super::depot::hit(&f.db, &f.world, f.system, f.ship, item, 1.0e12, item as u64).await;
            bounded("beacon destruction", async {
                while space_items::get(&f.db, item).await.unwrap().is_some() { tokio::task::yield_now().await; }
            }).await;
            assert!(load_items(&f.db, ItemQuery::Id(item)).await.unwrap().is_empty());
        }
    }).await;
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with real SDE; run this exact test in its own process"]
async fn cold_beacon_keeps_physical_deadlines_without_regranting_runtime_fleet() {
    start_beacon_content_host().await;
    let (fixture_tx, fixture_rx) = std::sync::mpsc::channel();
    let (mobile_tx, mobile_rx) = std::sync::mpsc::channel();
    let (keys_tx, keys_rx) = std::sync::mpsc::channel();
    let produced = cold_runtime(move || async move {
        let (mut f, _) = super::open(Some(fixture_tx)).await;
        crate::services::tests::fixture::park_clear_for_depot(&f.world, &f.sde, f.system, f.ship).await;
        let source = stock(&f, TYPE_COVERT_MOBILE_CYNOSURAL_BEACON).await;
        fleet(&mut f.client).await;
        let item = native_beacon_drop(&mut f, source).await;
        let before = state(&f.db, item).await;
        mobile_tx.send((item, Some((before.deployment_id, 0)))).unwrap();
        let inhibitor_source = stock(&f, infinity_sde::space_components::cyno::TYPE_MOBILE_CYNOSURAL_INHIBITOR).await;
        let inhibitor = native_beacon_drop(&mut f, inhibitor_source).await;
        let inhibitor_state = state(&f.db, inhibitor).await;
        mobile_tx.send((inhibitor, Some((inhibitor_state.deployment_id, 0)))).unwrap();
        keys_tx.send((f.owner, f.system, item, before.deployment_id, before.phase_ready_at, before.expires_at, inhibitor)).unwrap();
        f.world.flush_positions().await.unwrap();
    }).await;
    let outcome = match produced {
        Err(error) => Err(error),
        Ok(()) => {
            let (owner, system, item, deployment, ready, expires, inhibitor) = keys_rx.recv().unwrap();
            cold_runtime(move || async move {
                let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
                let sde = crate::tests::shared_sde(&db).await;
                let world = crate::space::World::new(db.clone(), sde, 1);
                let (tx, mut notifications) = tokio::sync::mpsc::unbounded_channel();
                world.register_pilot(owner, tx);
                world.system(system).await.unwrap();
                assert_eq!(world.with(system, move |s| {
                    let row = s.deployable(item).unwrap();
                    assert!(s.ball(item).is_some());
                    (row.deployment_id, row.current.phase_ready_at, row.current.expires_at)
                }).await.unwrap(), (deployment, ready, expires));
                tokio::time::timeout(Duration::from_secs(80), async {
                    while world.with(system, move |s| s.deployable(item).unwrap().current.phase != "active"
                        || !s.cyno_suppressed(inhibitor)).await.unwrap() {
                        assert!(world.after(system, 1_000).await);
                    }
                }).await.expect("cold beacon activation");
                while let Ok((event, _)) = notifications.try_recv() {
                    assert_ne!(event, "OnFleetJumpBeaconDeployableChange", "physical restoration must not recreate a fleet grant");
                }
                world.flush_positions().await.unwrap();
                let saved = state(&db, item).await;
                assert_eq!((saved.phase.as_str(), saved.expires_at), ("active", expires));
                assert_eq!(world.with(system, move |s| s.cyno_jammer_state(item)).await.flatten(), Some(0),
                    "cold physical inhibitor suppresses its local restored beacon without a fleet grant");
                crate::services::fleets::lifecycle::leave(&world, owner);
            }).await
        }
    };
    super::runtime::finish_owned(fixture_rx, mobile_rx, outcome).await;
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with real SDE; run this exact test in its own process"]
async fn inhibitor_launch_suppresses_local_beacon_admission_and_destruction_reports_once() {
    use infinity_sde::space_components::cyno::TYPE_MOBILE_CYNOSURAL_INHIBITOR;
    start_beacon_content_host().await;
    owned_case(|mut f, _, mobile| async move {
        crate::services::tests::fixture::park_clear_for_depot(&f.world, &f.sde, f.system, f.ship).await;
        let online = f.world.online_session(f.owner);
        let (tx, mut notifications) = tokio::sync::mpsc::unbounded_channel();
        f.client.notify_tx = tx.clone();
        f.world.register_pilot(f.owner, tx);
        f.world.set_online_session(f.owner, online);
        let source = stock(&f, TYPE_MOBILE_CYNOSURAL_INHIBITOR).await;
        let required: Vec<_> = infinity_social::skills::requirements::requirements(&f.sde, TYPE_MOBILE_CYNOSURAL_INHIBITOR).collect();
        let owner = f.owner;
        crate::services::skills::gm::apply(&mut f.client, owner,
            infinity_social::skills::gm::Change::Set(required.iter().map(|&(skill, _)| (skill, 0)).collect())).await.unwrap();
        drop_refuses(&mut f, source).await;
        crate::services::skills::gm::apply(&mut f.client, owner,
            infinity_social::skills::gm::Change::Set(required)).await.unwrap();
        let item = native_beacon_drop(&mut f, source).await;
        let deployed_state = state(&f.db, item).await;
        mobile.send((item, Some((deployed_state.deployment_id, 0)))).unwrap();
        let ship = f.ship;
        assert_eq!(f.world.with(f.system, move |s| s.cyno_jammer_state(ship)).await.flatten(), Some(deployed_state.phase_ready_at));
        assert_eq!(deployed_state.phase_ready_at - deployed_state.deployed_at, 60 * infinity_core::consts::FILETIME_SECOND);
        assert_eq!(deployed_state.expires_at - deployed_state.deployed_at, 3600 * infinity_core::consts::FILETIME_SECOND);
        assert_eq!(row(&f.db, source).await.4, 1);
        assert!(native_scoop(&mut f.client, f.system, item).await.is_err());
        tokio::time::timeout(Duration::from_secs(80), async {
            while !f.world.with(f.system, move |s| s.cyno_suppressed(ship)).await.unwrap() {
                assert!(f.world.after(f.system, 1_000).await);
            }
        }).await.expect("real inhibitor activation");
        let query = Call { request: None, service: "beyonce", method: "GetCynoJammerState", args: &[], kwargs: &Value::None, bound: false, bind_params: None };
        assert_eq!(crate::services::dispatch(&mut f.client, &query).await.unwrap(), Value::Int(0));
        let states: Vec<_> = std::iter::from_fn(|| notifications.try_recv().ok())
            .filter(|(event, _)| event == "OnCynoJammerChanged").map(|(_, args)| args).collect();
        assert!(states.contains(&vec![Value::Int(f.system), Value::Int(deployed_state.phase_ready_at)]));
        assert!(states.contains(&vec![Value::Int(f.system), Value::Int(0)]));
        let origin = f.world.with(f.system, move |s| s.sample_position(ship).unwrap()).await.unwrap();
        f.world.with(f.system, move |s| s.command(ship, move |ball, _, _| {
            ball.pos = crate::space::add(origin, [150_000.0, 0.0, 0.0]); Vec::new()
        })).await.unwrap();
        assert!(f.world.after(f.system, 1_100).await);
        assert_eq!(crate::services::dispatch(&mut f.client, &query).await.unwrap(), Value::None);
        assert!(std::iter::from_fn(|| notifications.try_recv().ok())
            .any(|(event, args)| event == "OnCynoJammerChanged" && args == vec![Value::Int(f.system), Value::None]));
        f.world.with(f.system, move |s| s.command(ship, move |ball, _, _| { ball.pos = origin; Vec::new() })).await.unwrap();
        assert!(f.world.after(f.system, 1_100).await);
        assert!(std::iter::from_fn(|| notifications.try_recv().ok())
            .any(|(event, args)| event == "OnCynoJammerChanged" && args == vec![Value::Int(f.system), Value::Int(0)]),
            "returning into range restores the active view before the last inhibitor is destroyed");
        fleet(&mut f.client).await;
        let ordinary = stock(&f, TYPE_MOBILE_CYNOSURAL_BEACON).await;
        drop_refuses(&mut f, ordinary).await;
        let covert = stock(&f, TYPE_COVERT_MOBILE_CYNOSURAL_BEACON).await;
        let beacon = native_beacon_drop(&mut f, covert).await;
        let beacon_state = state(&f.db, beacon).await;
        mobile.send((beacon, Some((beacon_state.deployment_id, 0)))).unwrap();
        let before = infinity_storage::dao::killmails::list(&f.db,
            infinity_storage::dao::killmails::Filter::AssetLosses, f.owner, None, 100).await.unwrap().len();
        let balance = infinity_storage::dao::wallets::characters::balance(&f.db, f.owner).await.unwrap();
        let kills = infinity_storage::dao::items::ship_appearance::load(&f.db, ship).await.unwrap().unwrap().player_kills;
        super::depot::hit(&f.db, &f.world, f.system, f.ship, item, 1.0e12, item as u64).await;
        bounded("inhibitor destruction", async {
            while space_items::get(&f.db, item).await.unwrap().is_some() { tokio::task::yield_now().await; }
        }).await;
        assert_eq!(crate::services::dispatch(&mut f.client, &query).await.unwrap(), Value::None);
        let after_destruction: Vec<_> = std::iter::from_fn(|| notifications.try_recv().ok())
            .filter(|(event, _)| event == "OnCynoJammerChanged").map(|(_, args)| args).collect();
        assert_eq!(after_destruction, vec![vec![Value::Int(f.system), Value::None]],
            "retiring the last inhibitor clears the pilot view even while the covert beacon remains");
        assert_eq!(f.world.with(f.system, move |s| s.pilot_ball(owner).unwrap().id).await.unwrap(), ship);
        let reports = infinity_storage::dao::killmails::list(&f.db,
            infinity_storage::dao::killmails::Filter::AssetLosses, f.owner, None, 100).await.unwrap();
        assert_eq!(reports.len(), before + 1);
        let report = reports.iter().find(|report| report.victim_ship_type == TYPE_MOBILE_CYNOSURAL_INHIBITOR).unwrap();
        assert_eq!(report.victim_character_id, None);
        assert_eq!(report.final_char_id, Some(f.owner));
        assert!(report.damage_taken > 0.0);
        f.world.with(f.system, move |s| s.command(ship, |ball, _, _| {
            ball.pos[0] += 20_000.0; Vec::new()
        })).await.unwrap();
        assert!(f.world.after(f.system, 1_100).await);
        assert_eq!(crate::services::dispatch(&mut f.client, &query).await.unwrap(), Value::None);
        assert!(!std::iter::from_fn(|| notifications.try_recv().ok())
            .any(|(event, _)| event == "OnCynoJammerChanged"),
            "movement with no inhibitors must not retain or republish the retired view");
        let second = native_beacon_drop(&mut f, ordinary).await;
        let second_state = state(&f.db, second).await;
        mobile.send((second, Some((second_state.deployment_id, 0)))).unwrap();
        for target in [beacon, second] {
            super::depot::hit(&f.db, &f.world, f.system, f.ship, target, 1.0e12, target as u64).await;
            bounded("driverless beacon destruction", async {
                while space_items::get(&f.db, target).await.unwrap().is_some() { tokio::task::yield_now().await; }
            }).await;
        }
        let reports = infinity_storage::dao::killmails::list(&f.db,
            infinity_storage::dao::killmails::Filter::AssetLosses, f.owner, None, 100).await.unwrap();
        assert_eq!(reports.len(), before + 3);
        for type_id in [TYPE_MOBILE_CYNOSURAL_INHIBITOR, TYPE_MOBILE_CYNOSURAL_BEACON, TYPE_COVERT_MOBILE_CYNOSURAL_BEACON] {
            let reports: Vec<_> = reports.iter().filter(|report| report.victim_ship_type == type_id).collect();
            assert_eq!(reports.len(), 1);
            assert_eq!(reports[0].victim_character_id, None);
            assert_eq!(reports[0].final_char_id, Some(f.owner));
        }
        let losses = crate::services::dispatch(&mut f.client, &Call { request: None,
            service: "corpRegistry", method: "GetRecentLosses", args: &[Value::Int(10)],
            kwargs: &Value::None, bound: false, bind_params: None,
        }).await.unwrap();
        let losses = losses.items().expect("native owner loss list");
        assert_eq!(losses.len(), before + 3);
        for report in losses {
            assert_eq!(infinity_service::values::value_field(report, "victimCharacterID"), Some(&Value::None));
            assert_eq!(infinity_service::values::value_field(report, "finalCharacterID"), Some(&Value::Int(f.owner)));
        }
        assert_eq!(infinity_storage::dao::wallets::characters::balance(&f.db, f.owner).await.unwrap(), balance);
        assert_eq!(infinity_storage::dao::items::ship_appearance::load(&f.db, ship).await.unwrap().unwrap().player_kills, kills);
        assert_eq!(f.world.with(f.system, move |s| s.pilot_ball(owner).unwrap().id).await.unwrap(), ship);
    }).await;
}
