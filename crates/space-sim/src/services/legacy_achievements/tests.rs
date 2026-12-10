//! Real legacy task RPC flow: AND thresholds, replay, spoof refusal and relog.
//! Requires the dedicated database and its real startup static-data projection.
use std::collections::BTreeMap;
use crate::{client::Client, db::Db};
use infinity_core::time::filetime_now;
use infinity_service::call::Call;
use infinity_storage::dao::legacy_achievements as dao;
use marshal::Value;
use crate::services::tests::{client, fixture};
use serde_json::{json, Value as Json};

fn hex(bytes: &[u8]) -> String { bytes.iter().map(|byte| format!("{byte:02x}")).collect() }
fn completed(reply: &Value) -> BTreeMap<i64, i64> {
    let Value::Dict(fields) = reply else { panic!("expected tracker dict") };
    let Value::Dict(entries) = &fields.iter().find(|(key, _)| key.as_text().as_deref() == Some("completedDict")).unwrap().1 else { panic!("expected completion dict") };
    entries.iter().map(|(id, at)| (id.as_int().unwrap(), at.as_int().unwrap())).collect()
}
async fn invoke(client: &mut Client, method: &str, args: &[Value]) -> (Value, Json) {
    let kwargs = Value::Dict(vec![]);
    let call = Call { request: None, service: "monolithTaskTrackerMgr", method, args, kwargs: &kwargs, bound: false, bind_params: None };
    let reply = crate::services::dispatch(client, &call).await.unwrap();
    let args_bytes = marshal::dumps(&Value::Tuple(args.to_vec()));
    let result_bytes = marshal::dumps(&reply);
    assert_eq!(marshal::loads(&result_bytes).unwrap(), reply);
    (reply, json!({"args_hex": hex(&args_bytes), "result_hex": hex(&result_bytes)}))
}
async fn capture(client: &mut Client, name: &str, args: &[Value]) -> (Value, Json) {
    let (_, update) = invoke(client, "UpdateClientAchievmentsAndCounters", args).await;
    let (fetch, fetch_call) = invoke(client, "GetCompletedAchievementsAndClientEventCount", &[]).await;
    let (warp, warp_call) = invoke(client, "HasEverWarped", &[]).await;
    assert_eq!(warp, Value::Bool(false));
    let definitions: Vec<_> = client.sde.legacy_achievements.iter().map(|d| json!({
        "id": d.id, "enabled": d.enabled, "client": d.client,
        "conditions": d.conditions.iter().map(|c| json!({"event": c.event, "target": c.target})).collect::<Vec<_>>()
    })).collect();
    let result = json!({"layer":"marshal-call-args-and-result", "name":name,
        "charid":client.session.int("charid").unwrap(), "definitions":definitions,
        "calls": {"UpdateClientAchievmentsAndCounters":update,
            "GetCompletedAchievementsAndClientEventCount":fetch_call, "HasEverWarped":warp_call}});
    (fetch, result)
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE"]
async fn cumulative_snapshots_enforce_and_survive_replay_spoof_and_relogin() {
    crate::tests::init_config();
    let db = Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let owner = fixture::create(&db).await.unwrap();
    let (mut pilot, peer) = client(db.clone(), owner.character).await;
    let definition = pilot.sde.legacy_achievements.get(60).unwrap();
    assert!(definition.enabled && definition.client);
    assert_eq!(definition.conditions.len(), 2);
    assert!(definition.conditions.iter().all(|c| c.target == 1));
    let id = definition.id;
    let conditions: Vec<_> = definition.conditions.iter().map(|c| (c.event.clone(), c.target)).collect();
    let server = pilot.sde.legacy_achievements.iter().find(|d| d.enabled && !d.client && !d.conditions.is_empty()).unwrap();
    let server_id = server.id;
    let server_event = server.conditions[0].event.clone();
    let at = filetime_now() - 1;
    let hints = Value::Dict(vec![(Value::Int(id), Value::Int(at))]);
    let one = vec![Value::Dict(vec![]), Value::Dict(vec![(Value::str(&conditions[0].0), Value::Int(conditions[0].1))])];
    let (before, first_capture) = capture(&mut pilot, "and_before", &one).await;
    assert!(!completed(&before).contains_key(&id));
    assert!(!completed(&before).contains_key(&server_id));
    let all = vec![hints, Value::Dict(conditions.iter().map(|(name, count)| (Value::str(name), Value::Int(*count))).collect())];
    let (after, second_capture) = capture(&mut pilot, "and_after", &all).await;
    assert_eq!(completed(&after).get(&id), Some(&at));
    // Replaying the same cumulative snapshot and then a lower snapshot cannot
    // increment counters or change the first completion time.
    invoke(&mut pilot, "UpdateClientAchievmentsAndCounters", &all).await;
    let lower = vec![Value::Dict(vec![(Value::Int(id), Value::Int(at - 1))]),
        Value::Dict(conditions.iter().map(|(name, _)| (Value::str(name), Value::Int(0))).collect())];
    invoke(&mut pilot, "UpdateClientAchievmentsAndCounters", &lower).await;
    let spoof = vec![Value::Dict(vec![(Value::Int(server_id), Value::Int(at))]), Value::Dict(vec![(Value::str(&server_event), Value::Int(i64::MAX))])];
    invoke(&mut pilot, "UpdateClientAchievmentsAndCounters", &spoof).await;
    assert!(!dao::statistics(&db, owner.character).await.unwrap().iter().any(|r| r.event == server_event));
    drop(pilot);
    drop(peer);
    let (mut relogged, _peer) = client(db.clone(), owner.character).await;
    let (recovered, _) = invoke(&mut relogged, "GetCompletedAchievementsAndClientEventCount", &[]).await;
    assert_eq!(recovered, after);
    assert!(!completed(&recovered).contains_key(&server_id));
    println!("LEGACY_ACHIEVEMENT_SCENARIOS={}", json!({"scenarios":[first_capture,second_capture]}));
    drop(relogged);
    fixture::cleanup(&db, owner).await.unwrap();
}
