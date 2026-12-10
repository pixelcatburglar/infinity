//! Owner Drop to activation, reinforcement and cold-recovery proofs for the
//! published Mobile Homes depot. They call the real ship RPC adapter, the
//! shared damage entry, the real lifecycle jobs and the cold loader; a durable
//! deadline is backdated rather than waiting out the component seconds.
use super::{jobs, native_drop, state};

use crate::services::drones::tests::fixture::Fixture;
use infinity_core::consts::{FLAG_CARGO, FILETIME_SECOND};
use marshal::Value;
use std::sync::Arc;
use crate::services::tests::fixture::native_drop_item;

/// `(account, character, ship, item, deployment, system)`; later messages merge.
type Keys = (i64, i64, i64, i64, i64, i64);

/// A real fixture with one published depot in the pilot's cargo, parked clear
/// of every obstacle the deploy component gates.
async fn depot_open(keys_tx: &std::sync::mpsc::Sender<Keys>, attributes: &[i32]) -> (Fixture, i32) {
    let mut fixture = Fixture::real_system_with_hold_attributes(attributes).await;
    // The producer's identity travels before any other side effect so the
    // cold side always has a scalar to clean up with.
    keys_tx.send((fixture.account, fixture.owner, fixture.ship, 0, 0, fixture.system)).unwrap();
    fixture.relocate_legal().await;
    let depot = fixture.sde.types.iter().find(|ty| fixture.sde.space_components.depot(ty.type_id).is_some()).expect("published mobile depot").type_id;
    let (owner, ship) = (fixture.owner, fixture.ship);
    fixture.db.execute("INSERT INTO game.items (type_id, owner_id, location_id, flag_id, quantity, singleton) VALUES ($1,$2,$3,$4,1,true)", &[&depot, &owner, &ship, &FLAG_CARGO]).await.unwrap();
    crate::services::tests::fixture::park_clear_for_depot(&fixture.world, &fixture.sde, fixture.system, ship).await;
    fixture.client.session.apply(vec![("solarsystemid", Value::Int(fixture.system)), ("shipid", Value::Int(ship)), ("charid", Value::Int(owner))]);
    (fixture, depot)
}

/// Backdate one durable deadline; the cold fold is the same path a restart takes.
async fn backdate(db: &crate::db::Db, item: i64) -> i64 {
    let past = infinity_core::time::filetime_now() - 1;
    db.execute("UPDATE game.space_item_state SET phase_ready_at=$2 WHERE item_id=$1", &[&item, &past]).await.unwrap();
    past
}

/// One facts source owned by the fixture's own pilot ship ball; the real
/// pilot lets `prepare_combat_source` resolve its controller. `sequence` is
/// the combat-source serial of this one runtime's hits.
async fn attacker_facts(world: &Arc<crate::space::World>, system: i64, ship: i64, sequence: u64) -> crate::space::combat_facts::CombatSource {
    let facts = world.with(system, move |system| {
        let Some(type_id) = system.ball(ship).map(|ball| ball.type_id) else {
            return Err(crate::space::combat_facts::Refusal::Invalid);
        };
        system.prepare_combat_source(ship, None, None, Some(type_id), infinity_service::facts::FactOrigin::Natural, crate::space::targeting::next_generation(), sequence, sequence, |_| true)
    }).await.expect("attacker system").expect("attacker combat source");
    facts
}

/// One attributed pilot-ship damage attempt through the shared guarded entry.
pub(super) async fn hit(db: &crate::db::Db, world: &Arc<crate::space::World>, system: i64, ship: i64, target: i64, raw: f64, sequence: u64) -> Option<crate::services::combat::damage::DamageOutcome> {
    let facts = attacker_facts(world, system, ship, sequence).await;
    crate::services::combat::damage::apply_damage_guarded(
        db, world, system, target, [raw; 4],
        crate::services::combat::damage::DamageSource {
            attacker_id: facts.actual_actor_character, attacker_ball_id: Some(facts.entity.item_id),
            source_ship_id: facts.context.ship_id, source_ship_type: facts.context.ship_type_id,
            weapon_type_id: facts.weapon_type_id, facts: Some(facts), ..Default::default()
        },
        false, |_| true,
    ).await.unwrap()
}

/// One lifecycle or expiry job row as the scheduler hands it to a runner.
pub(super) async fn lifecycle_job(db: &crate::db::Db, id: &str) -> infinity_storage::jobs::Job {
    let row = db.query_one("SELECT job_id, kind, due_at, payload FROM game.jobs WHERE job_id=$1", &[&id]).await.unwrap();
    infinity_storage::jobs::Job { id: row.get("job_id"), kind: row.get("kind"), due_at: row.get("due_at"), payload: row.get("payload") }
}

/// A real client bound to this runtime's world: session keys mirror the
/// fixture's own application so the invInventory/invBroker chain sees the
/// same pilot, ship and system.
pub(super) async fn cold_client(db: &crate::db::Db, sde: &Arc<infinity_sde::Sde>, world: &Arc<crate::space::World>, account: i64, owner: i64, ship: i64, system: i64, pilot: crate::space::Ball) -> (crate::client::Client, tokio::net::TcpStream) {
    let ship_type = pilot.type_id;
    world.add_ship(system, pilot).await.unwrap();
    let fit = crate::services::fit::Fit::load(db, sde.clone(), owner, ship).await.unwrap();
    let seed = crate::services::combat::prepare_condition_with_fit(db, ship, &fit.dogma).await.unwrap();
    world.with(system, move |s| s.install_condition(ship, seed.into_condition(), fit)).await.unwrap();
    crate::services::tests::fixture::bind_cold(world, system, ship_type, &[(owner, ship)]).await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let peer = tokio::net::TcpStream::connect(listener.local_addr().unwrap()).await.unwrap();
    let (stream, address) = listener.accept().await.unwrap();
    let cfg = Arc::new(infinity_config::Config::default());
    let login = crate::handshake::Login { user_id: account, user_name: "depot-access".into(), role: 0, client_id: owner, session_id: owner, language_id: "EN".into() };
    let mut client = crate::client::Client::new(infinity_wire::conn::Conn::new(stream, address), cfg.clone(), db.clone(), sde.clone(), crate::chat::Hub::new(&cfg.chat.domain, db.clone(), world.clone()), world.clone(), login);
    client.session.apply(vec![("charid", Value::Int(owner)), ("corpid", Value::Int(1)), ("shipid", Value::Int(ship)), ("solarsystemid", Value::Int(system)), ("solarsystemid2", Value::Int(system))]);
    world.register_pilot(owner, client.notify_tx.clone());
    (client, peer)
}

async fn cleanup(db: crate::db::Db, scalar: crate::services::tests::fixture::Fixture, item: i64, deployment: i64, outcome: std::thread::Result<()>) {
    super::runtime::cleanup_cold(&db, scalar, Some((item, Some((deployment, 0)))), outcome).await;
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with real SDE; run this exact test in its own process"]
async fn native_drop_deploys_then_cold_deadline_activates() {
    super::start_content_host().await;
    let (keys_tx, keys_rx) = std::sync::mpsc::channel::<Keys>();
    let (pilot_tx, pilot_rx) = std::sync::mpsc::channel();
    super::runtime::cold_runtime(move || async move {
        let (mut fixture, type_id) = depot_open(&keys_tx, &[]).await;
        let (account, owner, ship, system) = (fixture.account, fixture.owner, fixture.ship, fixture.system);
        let item = native_drop(&mut fixture, type_id, None).await;
        let before = state(&fixture.db, item).await;
        keys_tx.send((account, owner, ship, item, before.deployment_id, system)).unwrap();
        assert_eq!((before.kind.as_str(), before.phase.as_str()), (crate::services::ship::deployables::KIND_DEPOT, "deploying"));
        assert_eq!((before.field_radius_m, before.anchor_delay_ms, before.revision), (0.0, 0, 0));
        assert!(before.phase_ready_at > before.deployed_at && before.expires_at > before.phase_ready_at && before.decay_seconds > 0);
        for id in [jobs::lifecycle_id(before.deployment_id, 0), jobs::expiry_id(before.deployment_id, before.expires_at)] {
            lifecycle_job(&fixture.db, &id).await;
        }
        let definition = fixture.sde.space_components.depot(type_id).expect("depot definition");
        let observed = fixture.world.with(fixture.system, move |system| {
            let ball = system.ball(item)?;
            let ship_ball = system.ball(ship)?;
            let slim: std::collections::HashMap<_, _> = ball.slim.iter().cloned().collect();
            Some((crate::space::dist(ball.pos, ship_ball.pos), ball.owner_id, slim))
        }).await.flatten().expect("deployed depot ball");
        assert!((observed.0 - definition.deploy_range_m).abs() < 1.0, "drop places the depot one deploy range ahead");
        assert_eq!(observed.1, owner);
        assert!(observed.2.contains_key(&"component_activate") && observed.2.contains_key(&"component_reinforce")
            && observed.2.contains_key(&"component_decay") && observed.2.contains_key(&"activate_comp_durationSeconds"));
        let pilot = fixture.world.with(system, move |s| s.sampled_ball(ship)).await.unwrap().unwrap();
        pilot_tx.send(pilot).unwrap();
        backdate(&fixture.db, item).await;
    }).await.expect("producer runtime");
    let mut keys = keys_rx.recv().expect("fixture identities");
    for next in keys_rx.try_iter() { keys = next; }
    let (account, owner, ship, item, deployment, system) = keys;
    let pilot = pilot_rx.recv().unwrap();
    let next_pilot = pilot.clone();
    let scalar = crate::services::tests::fixture::Fixture { account, character: owner };
    let outcome = super::runtime::cold_runtime(move || async move {
        let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
        let sde = crate::tests::shared_sde(&db).await;
        let world = crate::space::World::new(db.clone(), sde.clone(), 1);
        world.system(system).await.unwrap();
        let admitted = world.with(system, move |s| s.deployable(item).map(|row| (row.saved.phase, row.current.phase))).await.unwrap().unwrap();
        assert_eq!(admitted, ("deploying", "active"), "the past deadline folds on cold admission");
        world.flush_positions().await.unwrap();
        let row = state(&db, item).await;
        assert_eq!((row.phase.as_str(), row.revision), ("active", 1));
        // The consumed activation job resolves as already consumed, not refused.
        jobs::handle_lifecycle(db.clone(), world.clone(), lifecycle_job(&db, &jobs::lifecycle_id(deployment, 0)).await).await.unwrap();
        let type_id = super::load_items(&db, super::ItemQuery::Id(item)).await.unwrap()[0].type_id;
        // A non-empty owner scoop ejects the whole cargo subtree into one
        // persistent can at the depot's position, never into the ship.
        let cargo: i64 = db.query_one("INSERT INTO game.items (type_id, owner_id, location_id, flag_id, quantity, singleton) VALUES ($1,$2,$3,0,5,false) RETURNING item_id",
            &[&type_id, &owner, &item]).await.unwrap().get("item_id");
        let nested: i64 = db.query_one("INSERT INTO game.items (type_id, owner_id, location_id, flag_id, quantity, singleton) VALUES ($1,$2,$3,0,1,true) RETURNING item_id",
            &[&infinity_core::consts::TYPE_CARGO_CONTAINER, &owner, &item]).await.unwrap().get("item_id");
        let nested_cargo: i64 = db.query_one("INSERT INTO game.items (type_id, owner_id, location_id, flag_id, quantity, singleton) VALUES ($1,$2,$3,0,2,false) RETURNING item_id",
            &[&type_id, &owner, &nested]).await.unwrap().get("item_id");
        let (mut client, _peer) = cold_client(&db, &sde, &world, account, owner, ship, system, pilot).await;
        super::native_scoop(&mut client, system, item).await.unwrap();
        let root = super::load_items(&db, super::ItemQuery::Id(item)).await.unwrap().pop().expect("scoop keeps the depot row");
        assert_eq!((root.location_id, root.flag_id), (ship, FLAG_CARGO));
        let can = super::space_items::in_system(&db, system).await.unwrap().into_iter()
            .find(|row| row.kind == crate::services::ship::deployables::KIND_DEPOT_CONTAINER).expect("ejected can lifecycle row");
        assert_eq!((can.phase.as_str(), can.decay_seconds, can.field_radius_m, can.anchor_delay_ms), ("active", 7200, 0.0, 0));
        let child = super::load_items(&db, super::ItemQuery::Id(cargo)).await.unwrap().pop().expect("cargo child remains");
        assert_eq!((child.location_id, child.flag_id), (can.item_id, 0));
        assert_eq!(super::load_items(&db, super::ItemQuery::Id(nested)).await.unwrap()[0].location_id, can.item_id);
        assert_eq!(super::load_items(&db, super::ItemQuery::Id(nested_cargo)).await.unwrap()[0].location_id, nested);
        let expiring: i64 = db.query_one("INSERT INTO game.items (type_id, owner_id, location_id, flag_id, quantity, singleton) VALUES ($1,$2,$3,$4,1,true) RETURNING item_id",
            &[&type_id, &owner, &ship, &FLAG_CARGO]).await.unwrap().get("item_id");
        native_drop_item(&mut client, system, expiring).await;
        let expiry_state = state(&db, expiring).await;
        let expiry_cargo: i64 = db.query_one("INSERT INTO game.items (type_id, owner_id, location_id, flag_id, quantity, singleton) VALUES ($1,$2,$3,0,1,false) RETURNING item_id",
            &[&type_id, &owner, &expiring]).await.unwrap().get("item_id");
        db.execute("UPDATE game.space_item_state SET expires_at=$2 WHERE item_id=$1", &[&expiring, &(infinity_core::time::filetime_now() - 1)]).await.unwrap();
        // The can's own expiry completes through the same lifecycle job and
        // takes its remaining cargo with it; the scooped receipt stays.
        let past = infinity_core::time::filetime_now() - 1;
        db.execute("UPDATE game.space_item_state SET expires_at=$2 WHERE item_id=$1", &[&can.item_id, &past]).await.unwrap();
        (can.item_id, can.deployment_id, can.expires_at, cargo, nested, nested_cargo, expiring, expiry_state.deployment_id, expiry_state.expires_at, expiry_cargo)
    }).await;
    let outcome = match outcome {
        Ok((can_id, can_deployment, can_expires, cargo, nested, nested_cargo, expiring, expiry_deployment, expiry_at, expiry_cargo)) => super::runtime::cold_runtime(move || async move {
            let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
            let sde = crate::tests::shared_sde(&db).await;
            let world = crate::space::World::new(db.clone(), sde.clone(), 1);
            jobs::handle_lifecycle(db.clone(), world.clone(), lifecycle_job(&db, &jobs::expiry_id(can_deployment, can_expires)).await).await.unwrap();
            jobs::handle_lifecycle(db.clone(), world.clone(), lifecycle_job(&db, &jobs::expiry_id(expiry_deployment, expiry_at)).await).await.unwrap();
            world.system(system).await.unwrap();
            assert!(super::space_items::get(&db, can_id).await.unwrap().is_none());
            assert!(super::load_items(&db, super::ItemQuery::Id(cargo)).await.unwrap().is_empty());
            assert!(super::load_items(&db, super::ItemQuery::Ids(&[nested, nested_cargo])).await.unwrap().is_empty());
            assert!(super::load_items(&db, super::ItemQuery::Ids(&[expiring, expiry_cargo])).await.unwrap().is_empty());
            assert!(!super::space_items::in_system(&db, system).await.unwrap().iter().any(|row| row.kind == crate::services::ship::deployables::KIND_DEPOT_CONTAINER));
            let (mut client, _peer) = cold_client(&db, &sde, &world, account, owner, ship, system, next_pilot).await;
            let type_id = super::load_items(&db, super::ItemQuery::Id(item)).await.unwrap()[0].type_id;
            let doomed: i64 = db.query_one("INSERT INTO game.items (type_id, owner_id, location_id, flag_id, quantity, singleton) VALUES ($1,$2,$3,$4,1,true) RETURNING item_id",
                &[&type_id, &owner, &ship, &FLAG_CARGO]).await.unwrap().get("item_id");
            native_drop_item(&mut client, system, doomed).await;
            let deployment = state(&db, doomed).await.deployment_id;
            let mut children = Vec::new();
            for _ in 0..4 {
                let id: i64 = db.query_one("INSERT INTO game.items (type_id, owner_id, location_id, flag_id, quantity, singleton) VALUES ($1,$2,$3,0,1,false) RETURNING item_id",
                    &[&type_id, &owner, &doomed]).await.unwrap().get("item_id");
                children.push(id);
            }
            assert!(hit(&db, &world, system, ship, doomed, 1e30, 8).await.is_some_and(|outcome| outcome.lethal));
            let receipt = super::space_items::receipt(&db, deployment).await.unwrap().expect("destruction receipt");
            assert_eq!(receipt.terminal_kind, "Destroyed");
            let evidence = receipt.cargo_evidence.expect("frozen cargo dispositions");
            let lines: Vec<crate::services::ship::deployables::cargo::TerminalCargoLine> = serde_json::from_value(evidence["cargo"].clone()).unwrap();
            let can = super::space_items::in_system(&db, system).await.unwrap().into_iter()
                .find(|row| row.kind == crate::services::ship::deployables::KIND_DEPOT_CONTAINER);
            for id in children {
                let line = lines.iter().find(|line| line.item_id == id).unwrap();
                let actual = super::load_items(&db, super::ItemQuery::Id(id)).await.unwrap();
                if line.to_can { assert_eq!(actual[0].location_id, can.as_ref().unwrap().item_id); }
                else { assert!(actual.is_empty()); }
            }
            assert_eq!(can.is_some(), lines.iter().any(|line| line.to_can));
        }).await,
        Err(error) => Err(error),
    };
    cleanup(crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap(), scalar, item, deployment, super::runtime::runtime_outcome(outcome.map(|_| ()))).await;
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with real SDE; run this exact test in its own process"]
async fn active_depot_reinforces_once_and_cold_exit_reanchors() {
    super::start_content_host().await;
    let (keys_tx, keys_rx) = std::sync::mpsc::channel::<Keys>();
    let (pilot_tx, pilot_rx) = std::sync::mpsc::channel();
    let producer = super::runtime::cold_runtime(move || async move {
        let (mut fixture, type_id) = depot_open(&keys_tx, &[]).await;
        let (account, owner, ship, system) = (fixture.account, fixture.owner, fixture.ship, fixture.system);
        let item = super::source_id(&fixture.db, owner, type_id).await;
        keys_tx.send((account, owner, ship, item, 0, system)).unwrap();
        native_drop_item(&mut fixture.client, system, item).await;
        let deployment = state(&fixture.db, item).await.deployment_id;
        keys_tx.send((account, owner, ship, item, deployment, system)).unwrap();
        pilot_tx.send(fixture.world.with(system, move |s| s.sampled_ball(ship)).await.unwrap().unwrap()).unwrap();
        backdate(&fixture.db, item).await;
    }).await;
    let mut keys = keys_rx.recv().expect("fixture identities");
    for next in keys_rx.try_iter() { keys = next; }
    if let Err(error) = producer {
        let (account, owner, _, item, deployment, _) = keys;
        let scalar = crate::services::tests::fixture::Fixture { account, character: owner };
        let mobile = (item != 0).then_some((item, (deployment != 0).then_some((deployment, 0))));
        super::runtime::cleanup_cold(&crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap(),
            scalar, mobile, super::runtime::runtime_outcome(Err(error))).await;
        unreachable!("cleanup resumes the producer panic");
    }
    let (account, owner, ship, item, deployment, system) = keys;
    let pilot = pilot_rx.recv().unwrap();
    let next_pilot = pilot.clone();
    let scalar = crate::services::tests::fixture::Fixture { account, character: owner };
    let reinforced = super::runtime::cold_runtime(move || async move {
        let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
        let sde = crate::tests::shared_sde(&db).await;
        let world = crate::space::World::new(db.clone(), sde.clone(), 1);
        world.system(system).await.unwrap();
        let admitted = world.with(system, move |s| s.deployable(item).map(|row| row.current.phase)).await.unwrap().unwrap();
        assert_eq!(admitted, "active");
        // Owner access on the real client chain: a proven open renews the
        // expiry, metadata never does, and each committed mutation renews it.
        let (mut client, _peer) = cold_client(&db, &sde, &world, account, owner, ship, system, pilot).await;
        let kwargs = Value::Dict(vec![]);
        let bound = Value::tuple([Value::Int(item)]);
        let expiry = |world: &Arc<crate::space::World>| {
            let world = Arc::clone(world);
            async move {
                world.with(system, move |s| s.deployable(item).map(|row| row.current.expires_at)).await.unwrap().unwrap()
            }
        };
        let first = expiry(&world).await;
        let opened = crate::services::dispatch(&mut client, &infinity_service::call::Call { request: None,
            service: crate::services::inventory::INVENTORY, method: "List", args: &[], kwargs: &kwargs,
            bound: true, bind_params: Some(&bound),
        }).await.unwrap();
        assert!(opened.items().is_some(), "the owner opens the live depot");
        let renewed = expiry(&world).await;
        assert!(renewed > first, "a proven open renews the expiry");
        crate::services::dispatch(&mut client, &infinity_service::call::Call { request: None,
            service: crate::services::inventory::INVENTORY, method: "GetCapacity", args: &[], kwargs: &kwargs,
            bound: true, bind_params: Some(&bound),
        }).await.unwrap();
        assert_eq!(expiry(&world).await, renewed, "a capacity query never renews");
        let cargo_type = sde.types.iter().find(|ty| ty.published == Some(true)
            && ty.category_id != Some(infinity_core::consts::CATEGORY_SHIP)
            && ty.volume.is_some_and(|volume| volume > 0.0)).expect("published cargo").type_id;
        let cargo_id: i64 = db.query_one("INSERT INTO game.items (type_id, owner_id, location_id, flag_id, quantity, singleton) VALUES ($1,$2,$3,$4,4,false) RETURNING item_id",
            &[&cargo_type, &owner, &ship, &FLAG_CARGO]).await.unwrap().get("item_id");
        let flag_cargo = Value::dict([("flag", Value::Int(i64::from(FLAG_CARGO)))]);
        let moved = crate::services::dispatch(&mut client, &infinity_service::call::Call { request: None,
            service: crate::services::inventory::INVENTORY, method: "Add",
            args: &[Value::Int(cargo_id), Value::Int(ship)], kwargs: &flag_cargo,
            bound: true, bind_params: Some(&bound),
        }).await.unwrap();
        let moved_id = moved.as_int().expect("a committed add lands in the depot bay");
        assert!(expiry(&world).await > renewed, "a committed mutation renews the expiry");
        let contents = crate::services::dispatch(&mut client, &infinity_service::call::Call { request: None,
            service: "invbroker", method: "GetContainerContents",
            args: &[Value::Int(item), Value::Int(system)], kwargs: &kwargs,
            bound: true, bind_params: Some(&Value::tuple([Value::Int(system), Value::Int(i64::from(infinity_core::consts::GROUP_SOLAR_SYSTEM))])),
        }).await.unwrap();
        assert!(contents.items().is_some_and(|rows| !rows.is_empty()), "broker contents sees the committed add");
        let ship_bound = Value::tuple([Value::Int(ship)]);
        let back = crate::services::dispatch(&mut client, &infinity_service::call::Call { request: None,
            service: crate::services::inventory::INVENTORY, method: "Add",
            args: &[Value::Int(moved_id), Value::Int(item)], kwargs: &flag_cargo,
            bound: true, bind_params: Some(&ship_bound),
        }).await.unwrap();
        assert!(back.as_int().is_some(), "the owner takes the item back out");
        let hull_type: i32 = db.query_one("SELECT type_id FROM game.items WHERE item_id=$1", &[&ship]).await.unwrap().get("type_id");
        let hull_cpu = sde.types.get(hull_type).and_then(|ty| ty.attribute(infinity_core::consts::dogma::ATTR_CPU_OUTPUT)).unwrap_or(0.0);
        let hull_power = sde.types.get(hull_type).and_then(|ty| ty.attribute(infinity_core::consts::dogma::ATTR_POWER_OUTPUT)).unwrap_or(0.0);
        let module_type = [
            (infinity_core::consts::dogma::EFFECT_MED_POWER, infinity_core::consts::dogma::ATTR_MED_SLOTS),
            (infinity_core::consts::dogma::EFFECT_LO_POWER, infinity_core::consts::dogma::ATTR_LOW_SLOTS),
            (infinity_core::consts::dogma::EFFECT_HI_POWER, infinity_core::consts::dogma::ATTR_HI_SLOTS),
        ].iter().find(|(_, attr)| sde.types.get(hull_type).and_then(|ty| ty.attribute(*attr)).is_some_and(|slots| slots > 0.0))
            .and_then(|(effect, _)| sde.types.iter()
                .find(|ty| ty.published == Some(true) && ty.category_id == Some(infinity_core::consts::CATEGORY_MODULE)
                    && sde.types.effects(ty.type_id).iter().any(|e| e.effect_id == *effect)
                    && ty.attribute(infinity_core::consts::dogma::ATTR_CPU).unwrap_or(0.0) <= hull_cpu
                    && ty.attribute(infinity_core::consts::dogma::ATTR_POWER).unwrap_or(0.0) <= hull_power)
                .map(|ty| ty.type_id))
            .expect("rack-compatible published module within hull budgets");
        let mut required: std::collections::BTreeMap<i32, i32> =
            infinity_social::skills::requirements::requirements(&sde, module_type).collect();
        let module = sde.types.get(module_type).expect("selected module type");
        for (&skill_attr, level_attr) in infinity_core::consts::dogma::ATTR_REQUIRED_SKILLS.iter().zip(infinity_core::consts::dogma::ATTR_REQUIRED_SKILL_LEVELS) {
            if let (Some(skill), Some(level)) = (module.attribute(skill_attr), module.attribute(level_attr)) {
                if skill > 0.0 && level > 0.0 {
                    required.entry(skill as i32).and_modify(|current| *current = (*current).max(level as i32)).or_insert(level as i32);
                }
            }
        }
        crate::services::skills::gm::apply(&mut client, owner, infinity_social::skills::gm::Change::Set(required.into_iter().collect())).await.unwrap();
        let module_id: i64 = db.query_one("INSERT INTO game.items (type_id, owner_id, location_id, flag_id, quantity, singleton) VALUES ($1,$2,$3,$4,1,true) RETURNING item_id",
            &[&module_type, &owner, &ship, &FLAG_CARGO]).await.unwrap().get("item_id");
        let before_refit = expiry(&world).await;
        let refit = crate::services::dispatch(&mut client, &infinity_service::call::Call { request: None,
            service: crate::services::inventory::INVENTORY, method: "Add",
            args: &[Value::Int(module_id), Value::Int(ship)], kwargs: &Value::dict([("flag", Value::Int(0))]),
            bound: true, bind_params: Some(&ship_bound),
        }).await.unwrap();
        assert!(refit.as_int().is_some(), "the live depot refits the active ship inside its fitting range");
        assert!(expiry(&world).await > before_refit, "a committed refit renews the facility's expiry");
        let (max, before) = world.with(system, move |s| s.combat_health_scalars(item)).await.unwrap().unwrap();
        let outcome = hit(&db, &world, system, ship, item, 1e30, 1).await.expect("crossing hit outcome");
        assert!(!outcome.lethal, "the clamped hit is never lethal");
        assert!((outcome.dealt - (before[0] - max[0] * 0.25)).abs() < 1e-3, "dealt equals the spent shield, not the raw hit");
        let (clamped, ready_at, phase) = world.with(system, move |s| {
            let record = s.combat_health_scalars(item)?;
            let row = s.deployable(item)?;
            Some((record.1, row.current.phase_ready_at, row.current.phase.to_owned()))
        }).await.unwrap().unwrap();
        assert_eq!(phase.as_str(), "reinforced");
        assert!((clamped[0] - max[0] * 0.25).abs() < 1e-3 && (clamped[1] - before[1]).abs() < 1e-6 && (clamped[2] - before[2]).abs() < 1e-6,
            "shield clamps at the threshold; armor and hull stay untouched");
        assert!(hit(&db, &world, system, ship, item, 1e30, 2).await.is_none(), "a reinforced depot is immune and never extends");
        let still = world.with(system, move |s| s.deployable(item).map(|row| row.current.phase_ready_at)).await.unwrap().unwrap();
        assert_eq!(still, ready_at, "the original deadline is never extended");
        // Reinforced rules on the same chain: open and take still work while
        // adds and refits refuse.
        let reopened = crate::services::dispatch(&mut client, &infinity_service::call::Call { request: None,
            service: crate::services::inventory::INVENTORY, method: "List", args: &[], kwargs: &kwargs,
            bound: true, bind_params: Some(&bound),
        }).await;
        assert!(reopened.is_ok(), "a reinforced depot still opens for its owner");
        let baseline = world.with(system, move |s| s.deployable(item).map(|row| (row.current.revision, row.current.expires_at))).await.unwrap().unwrap();
        let refused_add = crate::services::dispatch(&mut client, &infinity_service::call::Call { request: None,
            service: crate::services::inventory::INVENTORY, method: "Add",
            args: &[Value::Int(moved_id), Value::Int(ship)], kwargs: &flag_cargo,
            bound: true, bind_params: Some(&bound),
        }).await;
        assert!(refused_add.is_err(), "a reinforced depot refuses adds");
        let module_two: i64 = db.query_one("INSERT INTO game.items (type_id, owner_id, location_id, flag_id, quantity, singleton) VALUES ($1,$2,$3,$4,1,true) RETURNING item_id",
            &[&module_type, &owner, &ship, &FLAG_CARGO]).await.unwrap().get("item_id");
        let refused_refit = crate::services::dispatch(&mut client, &infinity_service::call::Call { request: None,
            service: crate::services::inventory::INVENTORY, method: "Add",
            args: &[Value::Int(module_two), Value::Int(ship)], kwargs: &Value::dict([("flag", Value::Int(0))]),
            bound: true, bind_params: Some(&ship_bound),
        }).await;
        assert!(refused_refit.is_err(), "a reinforced depot refuses refits");
        assert_eq!(world.with(system, move |s| s.deployable(item).map(|row| (row.current.revision, row.current.expires_at))).await.unwrap().unwrap(), baseline);
        world.flush_positions().await.unwrap();
        let row = state(&db, item).await;
        assert_eq!((row.phase.as_str(), row.revision, row.expires_at), ("reinforced", baseline.0, baseline.1));
        let item_type: i32 = db.query_one("SELECT type_id FROM game.items WHERE item_id=$1", &[&item]).await.unwrap().get("type_id");
        let definition = sde.space_components.depot(item_type).expect("depot definition");
        assert_eq!(row.phase_ready_at - row.phase_started_at, definition.reinforce_seconds * FILETIME_SECOND);
        lifecycle_job(&db, &jobs::lifecycle_id(deployment, row.revision)).await;
        let deadline = backdate(&db, item).await;
        (deadline, row.revision)
    }).await;
    let (deadline, operation) = match reinforced {
        Ok(value) => value,
        Err(error) => {
            cleanup(crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap(), scalar, item, deployment,
                super::runtime::runtime_outcome(Err(error))).await;
            unreachable!("cleanup resumes the reinforcement panic");
        }
    };
    let second = super::runtime::cold_runtime(move || async move {
        let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
        let sde = crate::tests::shared_sde(&db).await;
        let world = crate::space::World::new(db.clone(), sde.clone(), 1);
        world.system(system).await.unwrap();
        let (_client, _peer) = cold_client(&db, &sde, &world, account, owner, ship, system, next_pilot).await;
        let observed = world.with(system, move |s| {
            let phase = s.deployable(item)?.current.phase;
            let record = s.combat_condition_snapshot(item)?;
            let condition = record.single().expect("ordinary depot");
            Some((phase.to_owned(), condition.now[0], condition.shield_at))
        }).await.unwrap().unwrap();
        assert_eq!(observed.0.as_str(), "active");
        assert_eq!((observed.1, observed.2), (0.0, deadline), "exit zeroed the shield at its original deadline and recharges from there");
        let (_, before) = world.with(system, move |s| s.combat_health_scalars(item)).await.unwrap().unwrap();
        let outcome = hit(&db, &world, system, ship, item, 50.0, 3).await.expect("small hit outcome");
        assert!(!outcome.lethal && outcome.dealt > 0.0, "below the threshold a hit lands normally");
        let after = world.with(system, move |s| {
            let record = s.combat_health_scalars(item)?;
            Some((s.deployable(item)?.current.phase.to_owned(), record.1))
        }).await.unwrap().unwrap();
        assert_eq!(after.0.as_str(), "active");
        assert!(after.1[1] > before[1], "armor takes the damage; reinforcement is not armed below the threshold");
        for id in [jobs::lifecycle_id(deployment, 0)] {
            if db.query_opt("SELECT 1 FROM game.jobs WHERE job_id=$1", &[&id]).await.unwrap().is_some() {
                jobs::handle_lifecycle(db.clone(), world.clone(), lifecycle_job(&db, &id).await).await.unwrap();
            }
        }
        assert!(world.with(system, move |s| s.set_condition_fraction_mask(item, 0b001, 0.30)).await.unwrap(), "a legal repair path reaches the threshold");
        let rearmed = hit(&db, &world, system, ship, item, 1e30, 4).await.expect("re-armed hit outcome");
        assert!(!rearmed.lethal, "the re-armed clamp is not lethal");
        let phase = world.with(system, move |s| s.deployable(item).map(|row| row.current.phase.to_owned())).await.unwrap().unwrap();
        assert_eq!(phase.as_str(), "reinforced", "reaching the threshold re-arms the next qualifying hit");
        world.flush_positions().await.unwrap();
        // The earlier exit job stays armed because its deadline identity
        // survives re-arming.
        assert!(jobs::handle_lifecycle(db.clone(), world.clone(), lifecycle_job(&db, &jobs::lifecycle_id(deployment, operation)).await).await.is_err(),
            "a reinforced exit deadline is refused, never consumed early");
    }).await;
    cleanup(crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap(), scalar, item, deployment, super::runtime::runtime_outcome(second.map(|_| ()))).await;
}

async fn cargo_snapshot(db: &crate::db::Db, ship: i64) -> Vec<(i64, i64, i64, bool)> {
    let mut cargo = super::load_items(db, super::ItemQuery::LocationFlags(ship, &[FLAG_CARGO])).await.unwrap()
        .into_iter().map(|row| (row.item_id, row.owner_id, row.quantity, row.singleton)).collect::<Vec<_>>();
    cargo.sort_unstable_by_key(|row| row.0);
    cargo
}

async fn special_hold_scoop(attribute: i32, flag: i32, method: &'static str, reject_depot_hold: bool) {
    super::start_content_host().await;
    let (keys_tx, keys_rx) = std::sync::mpsc::channel::<Keys>();
    let producer = super::runtime::cold_runtime(move || async move {
        let (mut fixture, type_id) = depot_open(&keys_tx, &[attribute]).await;
        let (account, owner, ship, system) = (fixture.account, fixture.owner, fixture.ship, fixture.system);
        let item = super::source_id(&fixture.db, owner, type_id).await;
        keys_tx.send((account, owner, ship, item, 0, system)).unwrap();
        native_drop_item(&mut fixture.client, system, item).await;
        let deployment = state(&fixture.db, item).await.deployment_id;
        keys_tx.send((account, owner, ship, item, deployment, system)).unwrap();
        let pilot = fixture.world.with(system, move |s| s.sampled_ball(ship)).await.unwrap().unwrap();
        backdate(&fixture.db, item).await;
        pilot
    }).await;
    let mut keys = keys_rx.recv().expect("fixture identities");
    for next in keys_rx.try_iter() { keys = next; }
    let (account, owner, ship, item, deployment, system) = keys;
    let scalar = crate::services::tests::fixture::Fixture { account, character: owner };
    let outcome = match producer {
        Ok(pilot) => super::runtime::cold_runtime(move || async move {
            use crate::services::inventory::holds::{effective_capacity, CapacityLimit};
            use infinity_core::consts::{dogma::ATTR_SPECIAL_MOBILE_DEPOT_HOLD_CAPACITY, FLAG_MOBILE_DEPOT_HOLD, GROUP_SOLAR_SYSTEM};
            let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
            let sde = crate::tests::shared_sde(&db).await;
            let fit = crate::services::fit::Fit::load(&db, sde.clone(), owner, ship).await.unwrap();
            assert!(matches!(effective_capacity(&fit, flag), CapacityLimit::Finite(value) if value > 0.0), "selected hull must have the requested fitted hold");
            if reject_depot_hold {
                let hull = sde.types.get(pilot.type_id).unwrap();
                assert!(hull.attribute(ATTR_SPECIAL_MOBILE_DEPOT_HOLD_CAPACITY).is_none_or(|value| value == 0.0),
                    "infrastructure hull unexpectedly has a mobile depot hold: type {}", pilot.type_id);
                assert_eq!(effective_capacity(&fit, FLAG_MOBILE_DEPOT_HOLD), CapacityLimit::Finite(0.0));
            }
            let world = crate::space::World::new(db.clone(), sde.clone(), 1);
            world.system(system).await.unwrap();
            world.flush_positions().await.unwrap();
            let before = state(&db, item).await;
            assert_eq!(before.phase, "active");
            let original = super::row(&db, item).await;
            let (mut client, _peer) = cold_client(&db, &sde, &world, account, owner, ship, system, pilot).await;
            let kwargs = Value::None;
            let params = Value::tuple([Value::Int(system), Value::Int(i64::from(GROUP_SOLAR_SYSTEM))]);
            let args = [Value::Int(item)];
            let mut depot_cargo = None;
            if reject_depot_hold {
                let type_id = super::load_items(&db, super::ItemQuery::Id(item)).await.unwrap()[0].type_id;
                let child: i64 = db.query_one("INSERT INTO game.items (type_id, owner_id, location_id, flag_id, quantity, singleton) VALUES ($1,$2,$3,0,5,false) RETURNING item_id",
                    &[&type_id, &owner, &item]).await.unwrap().get("item_id");
                let child_before = super::row(&db, child).await;
                assert_eq!(child_before, (item, 0, owner, false, 5));
                depot_cargo = Some((child, child_before));
                let cargo = cargo_snapshot(&db, ship).await;
                let call = infinity_service::call::Call { request: None, service: "ship", method: "ScoopToMobileDepotHold", args: &args, kwargs: &kwargs, bound: true, bind_params: Some(&params) };
                let error = super::ship::dispatch(&mut client, &call).await.unwrap().expect_err("missing depot hold must refuse");
                assert!(matches!(&error, infinity_service::call::CallError::User { .. }), "expected user refusal, got {error:?}");
                assert_eq!(super::row(&db, child).await, child_before);
                assert_eq!(super::row(&db, item).await, original);
                let after = state(&db, item).await;
                assert_eq!((after.deployment_id, after.phase, after.expires_at),
                    (before.deployment_id, before.phase, before.expires_at));
                assert!(after.pending_terminal.is_none());
                assert!(world.with(system, move |s| s.ball(item).is_some()).await.unwrap());
                let after_cargo = cargo_snapshot(&db, ship).await;
                assert_eq!(after_cargo, cargo);
            }
            let call = infinity_service::call::Call { request: None, service: "ship", method, args: &args, kwargs: &kwargs, bound: true, bind_params: Some(&params) };
            super::ship::dispatch(&mut client, &call).await.unwrap().unwrap();
            assert_eq!(super::row(&db, item).await, (ship, flag, original.2, original.3, original.4));
            assert_eq!(original.2, owner);
            assert_eq!((original.3, original.4), (true, 1));
            assert!(super::space_items::get(&db, item).await.unwrap().is_none());
            assert_eq!(super::space_items::receipt(&db, deployment).await.unwrap().unwrap().terminal_kind, "Scoop");
            assert!(!world.with(system, move |s| s.ball(item).is_some()).await.unwrap());
            if let Some((child, child_before)) = depot_cargo {
                let cans: Vec<_> = super::space_items::in_system(&db, system).await.unwrap().into_iter()
                    .filter(|row| row.kind == crate::services::ship::deployables::KIND_DEPOT_CONTAINER).collect();
                assert_eq!(cans.len(), 1);
                assert_eq!(super::row(&db, child).await, (cans[0].item_id, child_before.1, child_before.2, child_before.3, child_before.4));
                let children = super::load_items(&db, super::ItemQuery::Location(cans[0].item_id)).await.unwrap();
                assert_eq!(children.len(), 1);
                assert_eq!(children[0].item_id, child);
            }
        }).await,
        Err(error) => Err(error),
    };
    cleanup(crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap(), scalar, item, deployment, super::runtime::runtime_outcome(outcome)).await;
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with real SDE; run this exact test in its own process"]
async fn native_depot_scoop_to_mobile_depot_hold() {
    special_hold_scoop(infinity_core::consts::dogma::ATTR_SPECIAL_MOBILE_DEPOT_HOLD_CAPACITY,
        infinity_core::consts::FLAG_MOBILE_DEPOT_HOLD, "ScoopToMobileDepotHold", false).await;
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with real SDE; run this exact test in its own process"]
async fn native_depot_scoop_to_infrastructure_after_missing_depot_hold_refusal() {
    special_hold_scoop(infinity_core::consts::dogma::ATTR_SPECIAL_COLONY_RESOURCES_HOLD_CAPACITY,
        infinity_core::consts::FLAG_COLONY_RESOURCES_HOLD, "ScoopToInfrastructureHold", true).await;
}
