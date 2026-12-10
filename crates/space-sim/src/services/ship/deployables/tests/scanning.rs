//! Real Drop, scan RPCs, actor cold loading and attributed destruction.
//! Protocol capture covers ConeScan and RequestScans replies; probe visibility
//! is asserted from the real stopped notification, not a fabricated UI packet.
#![cfg(all(feature = "tests-content", feature = "tests-ships", feature = "tests-combat"))]
use super::*;
use crate::services::tests::{fixture, journal::{Capture, HIC_DEPLOYABLES, plan_call, scalar}};
use crate::services::effects::tests::fixture as actors;
use infinity_service::values::value_field;
use serde_json::json;

// Published SDE fixture types: Mobile Scan Inhibitor, combat probe and Iris launcher.
const INHIBITOR: i32 = 33589;
const COMBAT_PROBE: i32 = 30028;
const LAUNCHER: i32 = 2083;
const SCAN_RANGE: f64 = 100_000.0;
const PROBE_RANGE: f64 = infinity_core::consts::AU * 0.5;

async fn rpc(c: &mut crate::client::Client, method: &str, args: &[Value]) -> Value {
    crate::services::dispatch(c, &Call { request: None, service: "scanMgr", method,
        args, kwargs: &Value::Dict(vec![]), bound: true, bind_params: Some(&Value::None),
    }).await.unwrap()
}

fn cone_args() -> [Value; 5] {
    [Value::Float(std::f64::consts::TAU), Value::Float(SCAN_RANGE),
        Value::Float(1.0), Value::Float(0.0), Value::Float(0.0)]
}

fn target_ids(rows: &Value, subjects: &[i64]) -> Vec<i64> {
    let mut found: Vec<_> = rows.items().unwrap().iter()
        .filter_map(|row| value_field(row, "id").and_then(Value::as_int))
        .filter(|id| subjects.contains(id)).collect();
    found.sort_unstable();
    found
}

fn probe_args(probes: &[i64], pos: [f64; 3]) -> [Value; 1] {
    [Value::Dict(probes.iter().map(|&id| (Value::Int(id), Value::dict([
        ("destination", Value::tuple(pos.into_iter().map(Value::Float))),
        ("scanRange", Value::Float(PROBE_RANGE)),
    ]))).collect())]
}

async fn stopped(rx: &mut tokio::sync::mpsc::UnboundedReceiver<(String, Vec<Value>)>) -> Vec<Value> {
    tokio::time::timeout(Duration::from_secs(40), async {
        loop {
            let (event, args) = rx.recv().await.expect("scan recipient");
            if event == "OnSystemScanStopped" { return args; }
        }
    }).await.expect("actor scan completion")
}

async fn scans(c: &mut crate::client::Client, rx: &mut tokio::sync::mpsc::UnboundedReceiver<(String, Vec<Value>)>, probes: &[i64], pos: [f64; 3], subjects: &[i64], expected: &[i64]) {
    let mut expected = expected.to_vec();
    expected.sort_unstable();
    assert_eq!(target_ids(&rpc(c, "ConeScan", &cone_args()).await, subjects), expected);
    assert_eq!(rpc(c, "RequestScans", &probe_args(probes, pos)).await, Value::None);
    let result = stopped(rx).await;
    assert_eq!(target_ids(&result[1], subjects), expected);
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with real SDE; run this exact test in its own process"]
async fn scan_inhibitor_hides_targets_and_cold_destruction_restores_scans() {
    start_content_host().await;
    let (fixtures_tx, fixtures_rx) = std::sync::mpsc::channel();
    let (mobile_tx, mobile_rx) = std::sync::mpsc::channel();
    let produced = cold_runtime(move || async move {
        let (mut f, _) = super::open(Some(fixtures_tx.clone())).await;
        fixture::park_clear_for_depot(&f.world, &f.sde, f.system, f.ship).await;
        let depot_type = f.sde.types.iter().find(|ty| f.sde.space_components.depot(ty.type_id).is_some()).unwrap().type_id;
        let required = [INHIBITOR, depot_type].into_iter().flat_map(|kind|
            infinity_social::skills::requirements::requirements(&f.sde, kind)).collect();
        let owner = f.owner;
        crate::services::skills::gm::apply(&mut f.client, owner,
            infinity_social::skills::gm::Change::Set(required)).await.unwrap();
        let depot = super::tractor_support::drop(&mut f, depot_type).await;
        let depot_state = state(&f.db, depot).await;
        mobile_tx.send((depot, Some((depot_state.deployment_id, 0)))).unwrap();
        let inhibitor = super::tractor_support::drop(&mut f, INHIBITOR).await;
        let deployed = state(&f.db, inhibitor).await;
        mobile_tx.send((inhibitor, Some((deployed.deployment_id, 0)))).unwrap();
        assert!(native_scoop(&mut f.client, f.system, inhibitor).await.is_err());
        let system = f.system;
        let ship = f.ship;
        let pos = f.world.with(system, move |s| s.sample_position(ship).unwrap()).await.unwrap();
        let scanner = fixture::create_ship(&f.db, fixture::scanning::HULL,
            fixture::ShipLocation::Space { system }, &[fixture::ShipItemSpec {
                type_id: LAUNCHER, flag_id: 27, quantity: 1, singleton: true, online: true, attributes: &[],
            }]).await.unwrap();
        fixtures_tx.send((scanner.account, scanner.character, scanner.ship)).unwrap();
        fixture::scanning::train(&f.db, &f.sde, scanner.character).await;
        let launcher = scanner.items[0];
        assert!(infinity_storage::dao::items::combat::apply_loads(&f.db, scanner.ship,
            &[(launcher, 27, COMBAT_PROBE, 4, 0, None)]).await.unwrap());
        let mut pilot = actors::ball(scanner.ship, fixture::scanning::HULL, scanner.character, Some(scanner.character), pos[0]);
        pilot.pos = crate::space::add(pos, [60_000.0, 0.0, 0.0]);
        let (mut c, _peer) = super::depot::cold_client(&f.db, &f.sde, &f.world,
            scanner.account, scanner.character, scanner.ship, system, pilot).await;
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        f.world.register_pilot(scanner.character, tx);
        let before = c.outbox.len();
        assert_eq!(crate::services::dispatch(&mut c, &Call { request: None, service: "dogmaIM", method: "LaunchProbes",
            args: &[Value::Int(launcher), Value::Int(4)], kwargs: &Value::Dict(vec![]), bound: false, bind_params: None,
        }).await.unwrap(), Value::None);
        let probes: Vec<_> = c.outbox[before..].iter().filter_map(|packet| {
            let infinity_wire::macho::Address::Broadcast { broadcast_id, .. } = &packet.destination else { return None; };
            if broadcast_id.as_text().as_deref() != Some("OnNewProbe") { return None; }
            let body = marshal::loads(packet.body[0].items().unwrap()[1].as_bytes().unwrap()).unwrap();
            let args = body.items().unwrap()[1].items().unwrap();
            value_field(&args[0], "probeID").and_then(Value::as_int)
        }).collect();
        assert_eq!(probes.len(), 4);
        let subjects = [ship, depot, inhibitor];
        // A deployed, not-yet-active inhibitor must not hide anything.
        scans(&mut c, &mut rx, &probes, pos, &subjects, &subjects).await;
        let job = super::depot::lifecycle_job(&f.db, &jobs::lifecycle_id(deployed.deployment_id, deployed.revision)).await;
        tokio::time::timeout(Duration::from_secs(80), async {
            while infinity_core::time::filetime_now() < job.due_at {
                assert!(f.world.after(system, 1_000).await);
            }
            jobs::handle_lifecycle(f.db.clone(), f.world.clone(), job).await.unwrap();
            assert!(f.world.with(system, move |s| s.scan_blocked(ship)).await.unwrap());
        }).await.expect("published inhibitor activation delay");
        let group = f.sde.types.get(INHIBITOR).unwrap().group_id.unwrap();
        let mut plan = vec![];
        plan_call(&mut plan, "active-cone", scanner.character, "scanMgr", "ConeScan",
            json!([std::f64::consts::TAU, SCAN_RANGE, 1.0, 0.0, 0.0]),
            json!({"type":"list","items":[{"type":"keyval","fields":[
                ["id",scalar("int",json!(inhibitor))], ["typeID",scalar("int",json!(INHIBITOR))],
                ["groupID",scalar("int",json!(group))]]}]}));
        let moved_json: serde_json::Map<String, serde_json::Value> = probes.iter().map(|id|
            (id.to_string(), json!({"destination":pos,"scanRange":PROBE_RANGE}))).collect();
        plan_call(&mut plan, "active-probes", scanner.character, "scanMgr", "RequestScans",
            json!([moved_json]), json!({"type":"none"}));
        for row in &mut plan { row["bind_params"] = serde_json::Value::Null; }
        plan.push(json!({"id":"active-targets","kind":"state","observed":{"visible_targets":[inhibitor]}}));
        let mut cap = Capture::freeze(HIC_DEPLOYABLES, "scan-inhibitor",
            "services::ship::deployables::tests::scanning::scan_inhibitor_hides_targets_and_cold_destruction_restores_scans", plan);
        let cone = cap.call(&mut c, "active-cone", "scanMgr", "ConeScan", &cone_args(), Some(&Value::None)).await.unwrap();
        assert_eq!(target_ids(&cone, &subjects), vec![inhibitor]);
        assert_eq!(cone.items().unwrap().len(), 1, "parked scene has no unrelated directional targets");
        assert_eq!(cap.call(&mut c, "active-probes", "scanMgr", "RequestScans",
            &probe_args(&probes, pos), Some(&Value::None)).await.unwrap(), Value::None);
        let result = stopped(&mut rx).await;
        let visible = target_ids(&result[1], &subjects);
        assert_eq!(visible, vec![inhibitor]);
        for subject in [ship, depot] {
            assert!(result[2].items().unwrap().contains(&Value::Int(subject)), "hidden combat results are removed from the client's scan cache");
        }
        cap.state("active-targets", json!({"visible_targets":visible}));
        cap.finish();
        f.world.flush_positions().await.unwrap();
        let source_ball = f.world.ball(system, ship).await.unwrap();
        let scan_ball = f.world.ball(system, scanner.ship).await.unwrap();
        (f.account, f.owner, ship, system, scanner.account, scanner.character, scanner.ship,
            source_ball, scan_ball, depot, inhibitor, deployed.deployment_id, deployed.expires_at, probes, pos)
    }).await;
    let outcome = match produced {
        Err(error) => Err(error),
        Ok((account, owner, ship, system, scan_account, scan_owner, scan_ship, source_ball,
            scan_ball, depot, inhibitor, deployment, expires, probes, pos)) => cold_runtime(move || async move {
            let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
            let sde = crate::tests::shared_sde(&db).await;
            let world = crate::space::World::new(db.clone(), sde.clone(), 1);
            let (source, _source_peer) = super::depot::cold_client(&db, &sde, &world, account, owner, ship, system, source_ball).await;
            let (mut scanner, _scan_peer) = super::depot::cold_client(&db, &sde, &world, scan_account, scan_owner, scan_ship, system, scan_ball).await;
            let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
            world.register_pilot(scan_owner, tx);
            assert_eq!(world.with(system, move |s| {
                let row = s.deployable(inhibitor).unwrap();
                (row.deployment_id, row.current.phase, row.current.expires_at, s.scan_blocked(ship), s.scan_blocked(depot), s.scan_blocked(inhibitor))
            }).await.unwrap(), (deployment, "active", expires, true, true, false));
            let subjects = [ship, depot, inhibitor];
            scans(&mut scanner, &mut rx, &probes, pos, &subjects, &[inhibitor]).await;
            super::depot::hit(&db, &world, system, ship, inhibitor, 1.0e12, inhibitor as u64).await;
            bounded("scan inhibitor destruction", async {
                while space_items::get(&db, inhibitor).await.unwrap().is_some() { tokio::task::yield_now().await; }
            }).await;
            scans(&mut scanner, &mut rx, &probes, pos, &subjects, &[ship, depot]).await;
            assert_eq!(rpc(&mut scanner, "DestroyProbe", &[Value::list(probes.into_iter().map(Value::Int))]).await, Value::None);
            drop(source);
            world.flush_positions().await.unwrap();
        }).await,
    };
    super::runtime::finish_owned(fixtures_rx, mobile_rx, outcome).await;
}
