//! Real standingMgr reads, followed by director kicks through corpRegistry.
use crate::{db::Db, services::tests::{self, fixture, organization_capture}};
use infinity_core::consts::{FILETIME_DAY, ROLE_DIRECTOR};
use infinity_service::{call::Call, values::{keyval, rowset}};
use marshal::Value;

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL and external flock"]
async fn corporation_standings_age_zero_mean_and_departure() {
    crate::tests::init_config();
    let db = Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let mut pilots = Vec::new();
    for _ in 0..5 { pilots.push(fixture::create(&db).await.unwrap()); }
    let (mut client, _peer) = tests::client(db.clone(), pilots[0].character).await;
    fixture::organization_content(&db, &client.sde, &client.world).await;
    let station = client.sde.map.stations().next().unwrap().station_id;
    let corp = fixture::create_corporation(&db, pilots[0].character, station).await.unwrap();
    let npc = client.sde.npc_corporations.iter().next().unwrap().corporation_id;
    let now = infinity_core::time::filetime_now();
    let ids: Vec<_> = pilots.iter().map(|pilot| pilot.character).collect();
    for (index, (age, standing)) in [(8, 0.0), (7, 4.0), (8, -2.0), (6, 10.0), (8, 0.0)].into_iter().enumerate() {
        let character = ids[index];
        fixture::assign_corporation(&db, character, corp, if index == 0 { ROLE_DIRECTOR } else { 0 }).await.unwrap();
        let start = now - age * FILETIME_DAY;
        db.execute("INSERT INTO game.employment_history(char_id,corporation_id,start_date) VALUES($1,$2,$3)", &[&character, &corp, &start]).await.unwrap();
        infinity_storage::dao::characters::standings::set(&db, character, npc, standing).await.unwrap();
    }
    client.session.apply(vec![("corpid", Value::Int(corp))]);
    let kwargs = Value::Dict(vec![]);
    let composition_args = [Value::Int(npc), Value::Int(corp)];
    let standings_call = Call { request: None, service: "standingMgr", method: "GetCorpStandings", args: &[], kwargs: &kwargs, bound: false, bind_params: None };
    let composition_call = Call { request: None, service: "standingMgr", method: "GetStandingCompositions", args: &composition_args, kwargs: &kwargs, bound: false, bind_params: None };
    let result = async {
        // A deterministic clock exercises the exact seven-day boundary using the
        // same production dispatcher and the actual compiled content projection.
        let pin = crate::lua::content_policy("corporation_standings").unwrap();
        let boundary = infinity_social::standings::standing_mgr::dispatch(&db, &client.sde, ids[0], pin.corporation_standings().unwrap(), now - 1, &standings_call).await.unwrap().unwrap();
        assert_eq!(boundary, rowset(&["fromID", "standing"], vec![vec![Value::Int(npc), Value::Float(-2.0)]]));
        let total = crate::services::dispatch(&mut client, &standings_call).await.unwrap();
        assert_eq!(total, rowset(&["fromID", "standing"], vec![vec![Value::Int(npc), Value::Float(1.0)]]));
        let composition = crate::services::dispatch(&mut client, &composition_call).await.unwrap();
        assert_eq!(composition, Value::list([
            keyval([("ownerID", Value::Int(ids[1])), ("standing", Value::Float(4.0))]),
            keyval([("ownerID", Value::Int(ids[2])), ("standing", Value::Float(-2.0))]),
        ]));
        let session = serde_json::json!({"charid":ids[0], "corpid":corp});
        let facts = serde_json::json!({"fromID":npc, "standing":1.0, "memberID":ids[1], "rows":[{"ownerID":ids[1],"standing":4.0},{"ownerID":ids[2],"standing":-2.0}]});
        organization_capture::record("corporation_standings_age_zero_mean_and_departure", "standings", &total, session.clone(), facts.clone(), None);
        organization_capture::record("corporation_standings_age_zero_mean_and_departure", "standing-composition", &composition, session, facts, None);
        let bind = Value::Int(corp);
        for (target, expected) in [(ids[1], Some(-2.0)), (ids[2], None)] {
            let args = [Value::Int(target)];
            let kick = Call { request: None, service: "corpRegistry", method: "KickOutMember", args: &args, kwargs: &kwargs, bound: true, bind_params: Some(&bind) };
            crate::services::dispatch(&mut client, &kick).await.unwrap();
            let total = crate::services::dispatch(&mut client, &standings_call).await.unwrap();
            let lines = expected.into_iter().map(|standing| vec![Value::Int(npc), Value::Float(standing)]).collect();
            assert_eq!(total, rowset(&["fromID", "standing"], lines));
        }
        assert_eq!(crate::services::dispatch(&mut client, &composition_call).await.unwrap(), Value::list([]));
    };
    // Keep fixture cleanup outside the assertion future, including on panic.
    let outcome = std::panic::AssertUnwindSafe(result);
    use futures_util::FutureExt;
    let outcome = outcome.catch_unwind().await;
    fixture::cleanup_corporation(&db, corp, &ids, 0).await.unwrap();
    for pilot in pilots { fixture::cleanup(&db, pilot).await.unwrap(); }
    if let Err(panic) = outcome { std::panic::resume_unwind(panic); }
}
