//! Real station-industry operations followed by map dispatch and boundary refusals.
//! Uses the shared character/corporation/socket fixtures and production industry
//! adapters. Private economy-domain fixture helpers are not widened for content
//! tests; item seeding uses the existing transfers DAO. No clocks, active jobs,
//! static rows or retail prices are rewritten to manufacture evidence.
use std::{collections::BTreeMap, sync::Arc};
use infinity_core::consts::{FLAG_HANGAR, INDUSTRY_JOB_STATUS_INSTALLED};
use infinity_economy::industry::Facility;
use infinity_sde::industry::{COPYING, MANUFACTURING};
use infinity_storage::dao::{industry as jobs, items::transfers, skills::training};
use marshal::Value;
use serde_json::json;
use crate::{db::Db, services::tests::{self, fixture}};
#[path = "industry_capture.rs"]
mod capture;

#[derive(Clone, Copy)]
struct Station { id: i64, system: i64, constellation: i64, region: i64 }

fn stations(sde: &infinity_sde::Sde) -> [Station; 2] {
    let mut choices = BTreeMap::new();
    for station in sde.map.stations() {
        let (Some(system), Some(constellation), Some(region), Some(_)) =
            (station.solar_system_id, station.constellation_id, station.region_id, station.type_id) else { continue };
        let Some(facility) = Facility::from_station(sde, station) else { continue };
        let activities = facility.activities();
        if activities.contains(&MANUFACTURING) && activities.contains(&COPYING) {
            choices.entry(system).or_insert(Station { id: station.station_id, system, constellation, region });
        }
    }
    let selected = choices.into_values().take(2).collect::<Vec<_>>();
    let [first, second] = selected.as_slice() else { panic!("two SDE systems with factory and laboratory stations") };
    assert!(first.system < second.system);
    [*first, *second]
}

async fn blueprint_type(db: &Db, sde: &infinity_sde::Sde) -> i32 {
    let prices = db.query("SELECT type_id, adjusted FROM game.retail_prices", &[]).await.unwrap()
        .into_iter().map(|row| (row.get::<_, i32>("type_id"), row.get::<_, f64>("adjusted"))).collect::<BTreeMap<_, _>>();
    sde.types.iter().find_map(|ty| {
        let manufacturing = sde.industry.activity(ty.type_id, MANUFACTURING)?;
        let copying = sde.industry.activity(ty.type_id, COPYING)?;
        let price = manufacturing.materials.iter().map(|(kind, quantity)| prices.get(kind).copied().unwrap_or(0.0) * *quantity as f64).sum::<f64>();
        (ty.published == Some(true) && ty.market_group_id.is_some() && sde.is_tradable(ty.type_id)
            && manufacturing.time > 0.0 && manufacturing.time < 1_000_000.0
            && copying.time > 0.0 && copying.time < 1_000_000.0 && copying.max_production_limit >= 1
            && !manufacturing.materials.is_empty() && manufacturing.products.len() == 1 && manufacturing.products[0].1 > 0
            && manufacturing.materials.iter().chain(&copying.materials).all(|(_, quantity)| *quantity > 0 && *quantity < 1_000_000)
            && (10_000.0..100_000_000.0).contains(&price)).then_some(ty.type_id)
    }).expect("priced, published manufacturing/copying blueprint from unchanged SDE")
}

async fn prepare(db: &Db, sde: &infinity_sde::Sde, actor: fixture::Fixture, station: Station, blueprint: i32) {
    infinity_storage::dao::characters::ship::location(db, actor.character, station.system, station.constellation, station.region).await.unwrap();
    db.execute("UPDATE game.characters SET station_id=$2, balance=1000000000 WHERE character_id=$1", &[&actor.character, &station.id]).await.unwrap();
    let mut skills = BTreeMap::<i32, i32>::new();
    for activity in [MANUFACTURING, COPYING] {
        for &(kind, level) in &sde.industry.activity(blueprint, activity).unwrap().skills {
            let required = skills.entry(kind).or_default();
            *required = (*required).max(level);
        }
    }
    for (kind, level) in skills { training::set_level(db, actor.character, kind, level, 0).await.unwrap(); }
}

async fn request(db: &Db, sde: &infinity_sde::Sde, owner: i64, station: Station, blueprint: i32, activity: i32, runs: i32) -> Value {
    let id = transfers::insert(db, blueprint, owner, station.id, FLAG_HANGAR, 1).await.unwrap();
    for &(kind, quantity) in &sde.industry.activity(blueprint, activity).unwrap().materials {
        transfers::insert(db, kind, owner, station.id, FLAG_HANGAR, quantity.max(1) * i64::from(runs)).await.unwrap();
    }
    let location = Value::dict([("itemID", Value::Int(station.id)), ("flagID", Value::Int(i64::from(FLAG_HANGAR))), ("ownerID", Value::Int(owner))]);
    Value::dict([("blueprintID", Value::Int(id)), ("facilityID", Value::Int(station.id)),
        ("activityID", Value::Int(i64::from(activity))), ("runs", Value::Int(i64::from(runs))),
        ("licensedRuns", Value::Int(1)), ("inputLocation", location.clone()), ("outputLocation", location)])
}

async fn client(db: &Db, sde: &Arc<infinity_sde::Sde>, actor: fixture::Fixture, corporation: i64, station: Station) -> (crate::client::Client, tokio::net::TcpStream) {
    let config = Arc::new(infinity_config::Config::default());
    let world = crate::space::World::new(db.clone(), sde.clone(), 1);
    let login = crate::handshake::Login { user_id: actor.account, user_name: "test".into(), role: 0,
        client_id: 1, session_id: actor.account, language_id: "EN".into() };
    let (_, peer, mut client) = tests::connected_client(db.clone(), sde.clone(), world, config, login).await;
    client.session.apply(vec![("charid", Value::Int(actor.character)), ("corpid", Value::Int(corporation)),
        ("stationid", Value::Int(station.id)), ("solarsystemid2", Value::Int(station.system))]);
    (client, peer)
}

#[tokio::test]
#[ignore = "requires dedicated quiet industry-job-free INFINITY_TEST_DATABASE_URL with SDE, external flock; optional INFINITY_MAP_INDUSTRY_CAPTURE_DIR and INFINITY_MAP_INDUSTRY_CAPTURE_RUN"]
async fn real_jobs_map_filters_cancel_retention_and_refusals() {
    crate::tests::init_config();
    let db = Db::connect(&crate::tests::database::test_database()).await.unwrap();
    assert_eq!(db.query_one("SELECT count(*) AS n FROM game.industry_jobs", &[]).await.unwrap().get::<_, i64>("n"), 0,
        "requires an industry-job-free dedicated database; never clears another owner's history");
    let sde = crate::tests::shared_sde(&db).await;
    let stations = stations(&sde);
    let blueprint = blueprint_type(&db, &sde).await;
    let actors = [fixture::create(&db).await.unwrap(), fixture::create(&db).await.unwrap()];
    let corporation = fixture::create_corporation(&db, actors[0].character, stations[0].id).await.unwrap();
    for index in 0..2 {
        fixture::assign_corporation(&db, actors[index].character, corporation, 0).await.unwrap();
        prepare(&db, &sde, actors[index], stations[index], blueprint).await;
    }
    let requests = [
        request(&db, &sde, actors[0].character, stations[0], blueprint, MANUFACTURING, 3).await,
        request(&db, &sde, actors[0].character, stations[0], blueprint, COPYING, 1).await,
        request(&db, &sde, actors[1].character, stations[1], blueprint, MANUFACTURING, 2).await,
    ];
    let (mut first, _first_peer) = client(&db, &sde, actors[0], corporation, stations[0]).await;
    let (mut second, _second_peer) = client(&db, &sde, actors[1], corporation, stations[1]).await;
    let mut capture = capture::Capture::new([actors[0].character, actors[1].character], [stations[0].system, stations[1].system]);
    let test_db = db.clone();
    let outcome = tokio::spawn(async move {
        let db = test_db;
        let mut ids = Vec::new();
        for (index, request) in requests.into_iter().enumerate() {
            let client = if index == 2 { &mut second } else { &mut first };
            let id = capture.operation(client, index, &[request]).await.as_int().unwrap();
            let job = jobs::job(&db, id).await.unwrap().unwrap();
            let expected = &capture.expected["jobs"][index];
            assert_eq!(job.owner, expected["owner_id"].as_i64().unwrap());
            assert_eq!(job.system, expected["solar_system_id"].as_i64().unwrap());
            assert_eq!(i64::from(job.activity), expected["activity_id"].as_i64().unwrap());
            assert_eq!(i64::from(job.runs), expected["runs"].as_i64().unwrap());
            assert_eq!(job.status, INDUSTRY_JOB_STATUS_INSTALLED);
            ids.push(id);
        }
        capture.map(&mut first, 0).await;
        capture.map(&mut second, 1).await;
        capture.map(&mut first, 2).await;
        capture.map(&mut first, 3).await;
        assert_eq!(capture.operation(&mut first, 3, &[Value::Int(ids[0]), Value::Int(stations[0].system)]).await, Value::None);
        capture.map(&mut first, 4).await;
        for index in 5..14 { capture.map(&mut first, index).await; }
        first.session.apply(vec![("charid", Value::None)]);
        for index in 14..17 { capture.map(&mut first, index).await; }
        let mut actual_jobs = Vec::new();
        for (index, id) in ids.into_iter().enumerate() {
            let job = jobs::job(&db, id).await.unwrap().unwrap();
            // industry.const: cancelled=102; the other two jobs remain installed.
            assert_eq!(job.status, if index == 0 { 102 } else { INDUSTRY_JOB_STATUS_INSTALLED });
            actual_jobs.push(json!({"key":capture.expected["jobs"][index]["key"],"job_id":id,
                "owner_id":job.owner,"solar_system_id":job.system,"activity_id":job.activity,
                "start_date":job.start,"runs":job.runs,"origin":"InstallJob","cancelled":job.status == 102}));
        }
        capture.save(actual_jobs);
    }).await;
    // Teardown, not a gameplay transition: only these two newly allocated installers.
    let owners = actors.iter().map(|actor| actor.character).collect::<Vec<_>>();
    db.transaction(|tx, _: &mut ()| {
        let owners = owners.clone();
        Box::pin(async move {
            tx.execute("DELETE FROM game.jobs WHERE job_id IN (SELECT 'industry.ready:' || job_id::text FROM game.industry_jobs WHERE installer_id=ANY($1))", &[&owners]).await?;
            tx.execute("DELETE FROM game.industry_jobs WHERE installer_id=ANY($1)", &[&owners]).await?;
            tx.execute("DELETE FROM game.blueprints WHERE item_id IN (SELECT item_id FROM game.items WHERE owner_id=ANY($1))", &[&owners]).await?;
            Ok::<_, infinity_storage::Error>(())
        })
    }, |(), ()| async { Ok(()) }).await.unwrap();
    fixture::cleanup_corporation(&db, corporation, &owners, 0).await.unwrap();
    for actor in actors { fixture::cleanup(&db, actor).await.unwrap(); }
    outcome.unwrap();
}
