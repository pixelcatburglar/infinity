//! Independent pre-action service oracles and lossless root-dispatch marshal
//! evidence. This does not claim TCP delivery or execution of a graphical client.
#[cfg(any(feature = "tests-social", feature = "tests-services", feature = "tests-economy", feature = "tests-content", feature = "tests-combat", feature = "tests-ships", feature = "tests-effects", feature = "tests-skills"))]
use infinity_service::call::{Call, CallError};
#[cfg(any(feature = "tests-social", feature = "tests-services", feature = "tests-economy", feature = "tests-content", feature = "tests-combat", feature = "tests-ships", feature = "tests-effects", feature = "tests-skills"))]
use marshal::Value;
use infinity_core::hash::{hex_bytes, sha256_hex};
use serde_json::{json, Value as Json};
use std::{io::{Read, Write}, path::PathBuf};
use sha2::Digest;

#[derive(Clone, Copy)]
pub(crate) struct CaptureConfig {
    consumer: &'static str,
    kind: &'static str,
    env_prefix: &'static str,
}
#[cfg(any(feature = "tests-services", feature = "tests-economy", feature = "tests-content"))]
pub(crate) const WALLET: CaptureConfig = CaptureConfig {
    consumer: "wallet-journal-and-contract-precision",
    kind: "wallet_journal_and_contract_precision_production_probe",
    env_prefix: "WALLET_JOURNAL",
};
#[cfg(any(feature = "tests-social", feature = "tests-services"))]
pub(crate) const CONTACTS_ACCESS: CaptureConfig = CaptureConfig {
    consumer: "personal-contact-labels-and-corp-access-groups",
    kind: "personal_contacts_corp_access_production_probe",
    env_prefix: "PERSONAL_CONTACTS_CORP_ACCESS",
};
#[cfg(any(feature = "tests-social", feature = "tests-runtime"))]
pub(crate) const FLEET_CHAT: CaptureConfig = CaptureConfig {
    consumer: "fleet-setup-and-chat-channels",
    kind: "fleet_setup_and_chat_channels_production_probe",
    env_prefix: "FLEET_CHAT",
};
#[cfg(any(feature = "tests-economy", feature = "tests-combat"))]
pub(crate) const AUTO_COMPRESSION_CRATES: CaptureConfig = CaptureConfig {
    consumer: "auto-compression-and-fitted-crates",
    kind: "auto_compression_and_fitted_crates_production_probe",
    env_prefix: "AUTO_COMPRESSION_CRATES",
};
#[cfg(any(feature = "tests-ships", feature = "tests-effects", all(feature = "tests-economy", feature = "tests-combat")))]
pub(crate) const HIC_DEPLOYABLES: CaptureConfig = CaptureConfig {
    consumer: "hic-modifiers-and-remaining-deployables",
    kind: "hic_deployables_production_probe",
    env_prefix: "HIC_DEPLOYABLES",
};

#[cfg(feature = "tests-skills")]
pub(crate) const ALPHA: CaptureConfig = CaptureConfig {
    consumer: "faction-police-and-alpha-clone-rules",
    kind: "alpha_clone_rules_production_probe",
    env_prefix: "ALPHA_CLONE",
};

#[cfg(any(feature = "tests-social", feature = "tests-services", feature = "tests-economy", feature = "tests-content", feature = "tests-combat", feature = "tests-ships", feature = "tests-effects", feature = "tests-skills"))]
pub(crate) fn scalar(kind: &str, value: Json) -> Json { json!({"type":kind,"value":value}) }
#[cfg(feature = "tests-services")]
pub(crate) fn query_row(from: i64, to: i64, bounds: [i64; 2], date: [i64; 2], amount: f64, balance: f64, description: &str) -> Json {
    json!({"type":"list","items":[{"type":"keyval","fields":[
        ["transactionID",{"type":"int","min":bounds[0],"max":bounds[1]}],
        ["transactionDate",{"type":"int","min":date[0],"max":date[1]}],
        ["entryTypeID",scalar("int",json!(10))], ["ownerID1",scalar("int",json!(from))],
        ["ownerID2",scalar("int",json!(to))], ["referenceID",scalar("int",json!(0))],
        ["amount",scalar("float",json!(amount))], ["balance",scalar("float",json!(balance))],
        ["description",scalar("text",json!(description))]
    ]}]})
}
#[cfg(any(feature = "tests-social", feature = "tests-services", feature = "tests-economy", feature = "tests-content", feature = "tests-combat", feature = "tests-ships", feature = "tests-effects", feature = "tests-skills"))]
pub(crate) fn plan_call(records: &mut Vec<Json>, id: &str, stream: i64, service: &str, method: &str, args: Json, expected: Json) {
    let call_id = records.len() + 1;
    for kind in ["request", "reply"] {
        records.push(json!({"id":id,"kind":kind,"stream":stream.to_string(),"service":service,"method":method,"call_id":call_id,"args":args,"kwargs":{},"expected":expected}));
    }
}
#[cfg(any(feature = "tests-social", feature = "tests-services", feature = "tests-economy", feature = "tests-content", feature = "tests-combat", feature = "tests-ships", feature = "tests-effects", feature = "tests-skills"))]
fn primitive(value: &Value) -> Json {
    match value {
        Value::None => Json::Null,
        Value::Int(v) => json!(v),
        Value::Bool(v) => json!(v),
        Value::Float(v) => json!(v),
        Value::Bytes(_) | Value::SharedBytes(_) | Value::Unicode(_) => json!(value.as_text().unwrap()),
        Value::List(values) | Value::Tuple(values) => Json::Array(values.iter().map(primitive).collect()),
        Value::Dict(values) => Json::Object(values.iter().map(|(k, v)| {
            let key = if let Value::Int(id) = k { id.to_string() } else { k.as_text().unwrap().into_owned() };
            (key, primitive(v))
        }).collect()),
        other => panic!("unsupported request value {other:?}"),
    }
}
pub(crate) struct Capture { config: CaptureConfig, directory: Option<PathBuf>, scenario: &'static str, run: String, receipt: Json, digest: String, expected: Vec<Json>, records: Vec<Json> }
fn put_new(path: PathBuf, bytes: &[u8]) {
    let mut file = std::fs::OpenOptions::new().write(true).create_new(true).open(path).unwrap();
    file.write_all(bytes).unwrap(); file.sync_all().unwrap();
}
impl Capture {
    pub fn freeze(config: CaptureConfig, scenario: &'static str, exact: &'static str, expected: Vec<Json>) -> Self {
        let directory = std::env::var_os(format!("{}_CAPTURE_DIR", config.env_prefix)).map(PathBuf::from);
        let source = directory.as_ref().map(|_| serde_json::from_slice::<Json>(&std::fs::read(std::env::var_os(format!("{}_SOURCE_RECEIPT", config.env_prefix)).expect("source receipt required")).unwrap()).unwrap());
        let run = source.as_ref().map(|s| s["run_id"].as_str().unwrap().to_owned()).unwrap_or_else(|| format!("{scenario}-{}", std::process::id()));
        let receipt = source.map(|source| {
            let argv: Vec<_> = std::env::args().collect();
            assert_eq!(source["producer_argv"], json!(argv));
            assert!(argv.iter().any(|a| a == "--exact") && argv.iter().any(|a| a == exact));
            for (key, size) in [("base_sha",40),("head_sha",40),("dirty_diff_sha256",64)] {
                let value = source[key].as_str().unwrap(); assert_eq!(value.len(), size);
                assert!(value.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()));
            }
            let binary = std::env::current_exe().unwrap();
            assert_eq!(PathBuf::from(source["binary_path"].as_str().unwrap()).canonicalize().unwrap(), binary.canonicalize().unwrap());
            let mut file = std::fs::File::open(binary).unwrap(); let mut hash = sha2::Sha256::new(); let mut buf = [0; 16384];
            loop { let n = file.read(&mut buf).unwrap(); if n == 0 { break; } hash.update(&buf[..n]); }
            json!({"source":source,"run_id":run,"argv":argv,"binary":hex_bytes(&hash.finalize())})
        }).unwrap_or(Json::Null);
        let oracle = json!({"schema":format!("{}-expectations-v1",config.consumer),"id":run,"kind":config.kind,"run_id":run,"scenario":scenario,"expectation_id":format!("{scenario}-v1"),"exact":exact,"records":expected});
        let bytes = if let Some(path) = std::env::var_os(format!("{}_EXPECTATIONS_JSON", config.env_prefix)) {
            let bytes = std::fs::read(path).unwrap();
            let supplied: Json = serde_json::from_slice(&bytes).unwrap();
            let core = oracle.as_object().unwrap();
            for (key, value) in core { assert_eq!(&supplied[key], value, "frozen oracle {key}"); }
            for key in supplied.as_object().unwrap().keys() {
                assert!(core.contains_key(key) || key == "client", "unexpected frozen oracle field {key}");
            }
            if let Some(client) = supplied.get("client") { assert!(client.is_object()); }
            bytes
        } else { serde_json::to_vec_pretty(&oracle).unwrap() };
        let digest = sha256_hex(&bytes);
        if let Some(dir) = &directory { put_new(dir.join(format!("{scenario}.expectations.json")), &bytes); put_new(dir.join(format!("{scenario}.freeze.sha256")), digest.as_bytes()); }
        Self { config, directory, scenario, run, receipt, digest, expected, records: vec![] }
    }
    fn push(&mut self, mut row: Json) {
        row["sequence"] = json!(self.records.len() + 1); row["expectations_sha256"] = json!(self.digest); self.records.push(row);
    }
    #[cfg(any(feature = "tests-social", feature = "tests-services", feature = "tests-economy", feature = "tests-content", feature = "tests-combat", feature = "tests-ships", feature = "tests-effects", feature = "tests-skills"))]
    pub async fn call(&mut self, c: &mut crate::client::Client, id: &str, service: &str, method: &str, args: &[Value], bind_params: Option<&Value>) -> Result<Value, CallError> {
        self.call_with_request(c, id, service, method, args, bind_params, None).await
    }
    #[cfg(any(feature = "tests-social", feature = "tests-services", feature = "tests-economy", feature = "tests-content", feature = "tests-combat", feature = "tests-ships", feature = "tests-effects", feature = "tests-skills"))]
    pub async fn call_with_request(&mut self, c: &mut crate::client::Client, id: &str, service: &str, method: &str, args: &[Value], bind_params: Option<&Value>, request_key: Option<infinity_service::call::RequestKey>) -> Result<Value, CallError> {
        let stream = c.session.int("charid").unwrap().to_string();
        let request = self.expected.iter().find(|r| r["id"] == id && r["kind"] == "request" && r["stream"] == stream).unwrap().clone();
        let kwargs = Value::Dict(vec![]);
        assert_eq!(request["service"], service);
        assert_eq!(request["method"], method);
        if let Some(key) = request_key {
            assert_eq!(request["request_session_id"], key.session_id);
            assert_eq!(request["request_call_id"], key.call_id);
        }
        let actual_args = primitive(&Value::Tuple(args.to_vec()));
        let actual_kwargs = primitive(&kwargs);
        assert_eq!(request["args"], actual_args, "request args differ from pre-action oracle");
        assert_eq!(request["kwargs"], actual_kwargs);
        let payload = Value::tuple([Value::Int(1), Value::str(method), Value::Tuple(args.to_vec()), kwargs.clone()]);
        let mut observed = request;
        observed["args"] = actual_args; observed["kwargs"] = actual_kwargs;
        if let Some(binding) = bind_params {
            let actual = primitive(binding);
            assert_eq!(observed["bind_params"], actual, "binding differs from pre-action oracle");
            observed["bind_params"] = actual;
            observed["bind_params_hex"] = json!(hex_bytes(&marshal::dumps(binding)));
        }
        let mut row = observed.clone(); row["evidence"] = json!("root-dispatch"); frame(&mut row, &payload); self.push(row);
        let call = Call { request: request_key, service, method, args, kwargs: &kwargs, bound: bind_params.is_some(), bind_params };
        let result = crate::services::dispatch(c, &call).await;
        let inner = match &result {
            Ok(value) => value.clone(),
            Err(CallError::User { msg, dict }) => infinity_service::values::user_error(msg, dict.clone()),
            other => panic!("unexpected internal error {other:?}"),
        };
        let mut reply = observed; reply["kind"] = json!("reply"); reply["evidence"] = json!("root-dispatch"); frame(&mut reply, &inner); self.push(reply);
        result
    }
    #[cfg(any(feature = "tests-social", feature = "tests-services", feature = "tests-economy", feature = "tests-content", feature = "tests-combat", feature = "tests-ships", feature = "tests-effects", feature = "tests-runtime"))]
    pub fn state(&mut self, id: &str, observed: Json) {
        let row = self.expected.iter().find(|r| r["id"] == id && r["kind"] == "state").unwrap().clone();
        assert_eq!(row["observed"], observed); self.push(row);
    }
    #[cfg(any(feature = "tests-social", feature = "tests-economy", feature = "tests-combat", feature = "tests-ships", feature = "tests-effects", feature = "tests-skills"))]
    pub fn notification(&mut self, id: &str, stream: i64, event: &str, args: &[Value]) {
        let stream = stream.to_string();
        let mut row = self.expected.iter().find(|r| r["id"] == id && r["kind"] == "notification" && r["stream"] == stream).unwrap().clone();
        assert_eq!(row["service"], event);
        row["evidence"] = json!("outgoing-notification");
        frame(&mut row, &Value::Tuple(args.to_vec()));
        self.push(row);
    }
    /// Retain every original payload from an outgoing Destiny stream, not a
    /// fabricated single notification or a filtered list of target events.
    #[cfg(feature = "tests-ships")]
    pub fn destiny_stream(&mut self, id: &str, stream: i64, payloads: &[Value]) {
        let stream = stream.to_string();
        let mut row = self.expected.iter().find(|row| row["id"] == id
            && row["kind"] == "notification" && row["stream"] == stream).unwrap().clone();
        assert_eq!(row["service"], "DoDestinyUpdate");
        assert!(payloads.iter().all(|value| value.as_bytes().is_some()));
        row["evidence"] = json!("outgoing-destiny-stream");
        frame(&mut row, &Value::List(payloads.to_vec()));
        self.push(row);
    }
    #[cfg(feature = "tests-runtime")]
    pub fn xmpp(&mut self, id: &str, request: &str, response: &str) {
        let mut row = self.expected.iter().find(|r| r["id"] == id && r["kind"] == "xmpp").unwrap().clone();
        for (prefix, bytes) in [("request_xml", request.as_bytes()), ("response_xml", response.as_bytes())] {
            row[format!("{prefix}_hex")] = json!(hex_bytes(bytes));
            row[format!("{prefix}_size")] = json!(bytes.len());
            row[format!("{prefix}_sha256")] = json!(sha256_hex(bytes));
        }
        self.push(row);
    }
    pub fn finish(self) {
        assert_eq!(self.records.len(), self.expected.len());
        if let Some(dir) = &self.directory {
            let output = json!({"schema":format!("{}-production-capture-v1",self.config.consumer),"id":self.run,"kind":self.config.kind,"scenario":self.scenario,"run_id":self.run,"receipt":self.receipt,"expectations_sha256":self.digest,"first_action":{"sequence":1,"expectations_sha256":self.digest},"records":self.records});
            put_new(dir.join(format!("{}.capture.json", self.scenario)), &serde_json::to_vec_pretty(&output).unwrap());
        }
    }
}
#[cfg(any(feature = "tests-social", feature = "tests-services", feature = "tests-economy", feature = "tests-content", feature = "tests-combat", feature = "tests-ships", feature = "tests-effects", feature = "tests-skills"))]
fn frame(row: &mut Json, value: &Value) {
    let bytes = marshal::dumps(value);
    row["marshal_hex"] = json!(hex_bytes(&bytes)); row["marshal_size"] = json!(bytes.len()); row["marshal_sha256"] = json!(sha256_hex(&bytes));
}
