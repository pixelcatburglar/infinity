use crate::client::Client;
use infinity_service::{call::CallError, values::keyval};
use marshal::Value;
#[path = "capture.rs"]
pub(crate) mod capture;
use capture::{Capture, Step, LINK_SLOT};

// Authored independently of the service codec. Optional state and ordered pairs
// deliberately cover more than presets/tabSetup/userSettings.
const PAYLOAD: &str = r#"[["flagOrder",[7,2]],["presets",[["combat",[["groups",[25,6]],["filteredStates",[9,1]]]]]],["shipLabelOrder",[2,1,2]],["shipLabels",[[2,[["type",2],["state",true]]],[1,[["type",1],["state",false]]]]],["tabSetup",[[0,[["name","Combat"],["overview","combat"]]]]],["userSettings",[["useSmallColorTags",true]]]]"#;

fn from_json(value: &serde_json::Value) -> Value {
    match value {
        serde_json::Value::Null => Value::None,
        serde_json::Value::Bool(value) => Value::Bool(*value),
        serde_json::Value::Number(value) => value.as_i64().map(Value::Int).unwrap_or_else(|| Value::Float(value.as_f64().unwrap())),
        serde_json::Value::String(value) => Value::unicode(value),
        serde_json::Value::Array(values) => Value::List(values.iter().map(from_json).collect()),
        serde_json::Value::Object(values) => Value::dict(values.iter().map(|(key, value)| (key.clone(), from_json(value)))),
    }
}
fn profile() -> (Value, serde_json::Value) {
    let pairs: serde_json::Value = serde_json::from_str(PAYLOAD).unwrap();
    let object = serde_json::Value::Object(pairs.as_array().unwrap().iter().map(|pair| (pair[0].as_str().unwrap().to_owned(), pair[1].clone())).collect());
    (from_json(&object), object)
}
fn step(id: &'static str, method: &'static str, args: Vec<Value>, expected: Value, coverage: &'static str) -> Step {
    Step { id, service: "overviewPresetMgr", method, args, expected, coverage, overview_data: None }
}
fn key(hash: &str, sq: i64) -> Value { Value::tuple([Value::str(hash), Value::Int(sq)]) }
fn refusal() -> Value {
    Value::tuple([Value::str("CustomNotify"), Value::dict([("notify", Value::unicode(infinity_core::messages::settings_sharing::INVALID))])])
}
async fn count(db: &crate::db::Db, user: i64) -> i64 {
    db.query_one("SELECT count(*) AS count FROM game.shared_setting_links WHERE creator_user_id = $1", &[&user]).await.unwrap().get("count")
}
fn bind(step: &mut Step, sq: i64) {
    if let Some(Value::Tuple(values)) = step.args.first_mut() { if values.get(1) == Some(&Value::Int(LINK_SLOT)) { values[1] = Value::Int(sq); } }
}
async fn success(capture: &mut Capture, client: &mut Client, step: &Step) -> Value {
    let value = capture.rpc(client, step).await.unwrap_or_else(|error| panic!("dispatch: {error:?}"));
    assert_eq!(marshal::loads(&marshal::dumps(&value)).unwrap(), value);
    value
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE"]
async fn dispatch_forwards_overview_and_reopens_immutable_snapshot() {
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let a = crate::services::tests::fixture::create(&db).await.unwrap();
    let b = crate::services::tests::fixture::create(&db).await.unwrap();
    let (mut creator, _peer) = crate::services::tests::client(db.clone(), a.character).await;
    creator.login.user_id = a.account;
    let (mut receiver, _peer) = crate::services::tests::client(db.clone(), b.character).await;
    receiver.login.user_id = b.account;
    let (data, overview_data) = profile();
    let hash = infinity_core::hash::sha256_hex(PAYLOAD.as_bytes());
    let store = step("overview-store", "StoreLinkAndGetID", vec![data], keyval([("hashvalue", Value::str(&hash)), ("sqID", Value::Int(LINK_SLOT))]), "store");
    let mut reads = [
        step("overview-forwarded", "GetStoredPreset", vec![key(&hash, LINK_SLOT)], Value::str(PAYLOAD), "forwarded"),
        step("overview-reopen", "GetStoredPreset", vec![key(&hash, LINK_SLOT)], Value::str(PAYLOAD), "reopen"),
    ];
    for read in &mut reads { read.overview_data = Some(overview_data.clone()); }
    let mut capture = Capture::new("share-reopen");
    capture.freeze(&creator, &store);
    for read in &reads { capture.freeze(&receiver, read); }
    let result: anyhow::Result<()> = async {
        let reply = success(&mut capture, &mut creator, &store).await;
        let Value::Instance(class, fields) = reply else { anyhow::bail!("not KeyVal") };
        anyhow::ensure!(class.as_text().is_some_and(|name| name == "utillib.KeyVal"), "wrong KeyVal class");
        let sq = fields.get("sqID").and_then(Value::as_int).unwrap();
        capture.bind_link(sq);
        anyhow::ensure!(*fields == Value::dict([("hashvalue", Value::str(&hash)), ("sqID", Value::Int(sq))]), "unexpected KeyVal fields");
        for read in &mut reads { bind(read, sq); }
        assert_eq!(success(&mut capture, &mut receiver, &reads[0]).await, reads[0].expected);
        drop(receiver);
        let reopened = crate::db::Db::connect(&crate::tests::database::test_database()).await?;
        let (mut receiver, _peer) = crate::services::tests::client(reopened, b.character).await;
        receiver.login.user_id = b.account;
        assert_eq!(success(&mut capture, &mut receiver, &reads[1]).await, reads[1].expected);
        Ok(())
    }.await;
    db.execute("DELETE FROM game.shared_setting_links WHERE creator_user_id = $1", &[&a.account]).await.unwrap();
    crate::services::tests::fixture::cleanup(&db, a).await.unwrap();
    crate::services::tests::fixture::cleanup(&db, b).await.unwrap();
    result.unwrap();
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE"]
async fn dispatch_isolates_full_keys_and_refuses_invalid_overview_without_rows() {
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let a = crate::services::tests::fixture::create(&db).await.unwrap();
    let (mut client, _peer) = crate::services::tests::client(db.clone(), a.character).await;
    client.login.user_id = a.account;
    let minimal = Value::dict([("presets", Value::list([]))]);
    let minimal_payload = "[[\"presets\",[]]]";
    let hash = infinity_core::hash::sha256_hex(minimal_payload.as_bytes());
    let store = step("isolation-store", "StoreLinkAndGetID", vec![minimal.clone()], keyval([("hashvalue", Value::str(&hash)), ("sqID", Value::Int(LINK_SLOT))]), "store");
    let mut cases = vec![
        step("missing", "GetStoredPreset", vec![key(&hash, 0)], Value::None, "missing"),
        step("hash-mismatch", "GetStoredPreset", vec![key("wrong", LINK_SLOT)], Value::None, "hash_mismatch"),
        Step { service: "sharedSettingsMgr", ..step("namespace", "GetStoredSharedSetting", vec![Value::tuple([Value::str(&hash), Value::Int(LINK_SLOT), Value::Int(2)])], Value::None, "namespace") },
        step("malformed", "StoreLinkAndGetID", vec![Value::dict([("presets", Value::list([Value::str("not a pair")]))])], refusal(), "malformed"),
        step("over-limit", "StoreLinkAndGetID", vec![Value::dict([("presets", Value::list([])), ("extra", Value::unicode("x".repeat(infinity_config::game().shared_settings.max_payload_bytes)))])], refusal(), "over_limit"),
        step("missing-presets", "StoreLinkAndGetID", vec![Value::dict([("tabSetup", Value::list([]))])], refusal(), "malformed"),
        step("malformed-key", "GetStoredPreset", vec![Value::tuple([Value::str(&hash)])], refusal(), "malformed"),
    ];
    let mut capture = Capture::new("isolation-refusal");
    capture.freeze(&client, &store);
    for case in &cases { capture.freeze(&client, case); }
    let result: anyhow::Result<()> = async {
        let reply = success(&mut capture, &mut client, &store).await;
        let Value::Instance(_, reply) = reply else { anyhow::bail!("not KeyVal") };
        let sq = reply.get("sqID").and_then(Value::as_int).unwrap();
        capture.bind_link(sq);
        for case in &mut cases {
            bind(case, sq);
            let before = count(&db, a.account).await;
            anyhow::ensure!(before == 1, "unexpected snapshot count before refusal");
            let result = capture.rpc(&mut client, case).await;
            if case.coverage == "malformed" || case.coverage == "over_limit" {
                let Err(CallError::User { msg, dict }) = result else { anyhow::bail!("invalid request accepted") };
                assert_eq!(Value::tuple([Value::str(msg), Value::dict(dict)]), case.expected);
                let after = count(&db, a.account).await;
                capture.row_count(case.id, before, after);
                assert_eq!(before, after);
            } else { assert_eq!(result.unwrap(), case.expected); }
        }
        // An ordinary shared link must not resolve through the overview pair key.
        let shared_args = [Value::Int(2), Value::dict([("filter", Value::tuple([Value::str("filter"), Value::Int(1), Value::list([])]))])];
        let kwargs = Value::None;
        let reply = crate::services::dispatch(&mut client, &infinity_service::call::Call { request: None, service: "sharedSettingsMgr", method: "StoreSettingLinkAndGetID", args: &shared_args, kwargs: &kwargs, bound: false, bind_params: None }).await.unwrap();
        let Value::Instance(_, reply) = reply else { anyhow::bail!("not KeyVal") };
        let shared_sq = reply.get("sqID").and_then(Value::as_int).unwrap();
        let shared_hash = reply.get("hashvalue").unwrap().clone();
        let args = [Value::tuple([shared_hash, Value::Int(shared_sq)])];
        assert_eq!(crate::services::dispatch(&mut client, &infinity_service::call::Call { request: None, service: "overviewPresetMgr", method: "GetStoredPreset", args: &args, kwargs: &kwargs, bound: false, bind_params: None }).await.unwrap(), Value::None);
        Ok(())
    }.await;
    db.execute("DELETE FROM game.shared_setting_links WHERE creator_user_id = $1", &[&a.account]).await.unwrap();
    crate::services::tests::fixture::cleanup(&db, a).await.unwrap();
    result.unwrap();
}
