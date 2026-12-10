//! Shared root-dispatch capture for container expiry and account-language flows.
//! Mirrors the scalar replies consumed by the container and session clients;
//! fixture callers supply all domain facts before dispatch, independently of replies.
//! Uses real Client session state and root service dispatch, without database access
//! or transport-envelope emulation. Only scalar replies and simple call arguments
//! are supported; post-rebuild observations never change frozen expectations.

use crate::client::Client;
use infinity_core::hash::{hex_bytes, sha256_hex};
use infinity_service::call::{Call, CallError, CallResult};
use marshal::Value;
use serde_json::{json, Value as Json};
use sha2::{Digest, Sha256};
use std::{io::{Read, Write}, path::PathBuf};

fn argument(value: &Value) -> Json {
    match value {
        Value::None => Json::Null,
        Value::Int(value) => json!(value),
        Value::Bytes(value) => json!(std::str::from_utf8(value).expect("UTF-8 call text")),
        Value::Unicode(value) => json!(value),
        Value::List(values) | Value::Tuple(values) => values.iter().map(argument).collect(),
        Value::Dict(values) => Json::Object(values.iter().map(|(key, value)| {
            (key.as_text().expect("text keyword").into_owned(), argument(value))
        }).collect()),
        other => panic!("unsupported capture argument: {other:?}"),
    }
}

pub(super) struct Capture {
    directory: PathBuf,
    scenario: String,
    run_id: String,
    receipt: Json,
    expectations_sha256: String,
    expectations: Vec<Json>,
    records: Vec<Json>,
}

impl Capture {
    /// Freeze every independently authored expectation before any scenario call.
    pub(super) fn new(scenario: &str, expectations: Vec<Json>) -> Option<Self> {
        let directory = PathBuf::from(std::env::var_os("EXPIRY_LANGUAGE_CAPTURE_DIR")?);
        assert!(matches!(scenario, "secure_expiry_public" | "language_rebuild" | "language_rejections"));
        let run_id = std::env::var("EXPIRY_LANGUAGE_RUN_ID").expect("capture run id required");
        assert!(!run_id.is_empty());
        let argv: Vec<_> = std::env::args().collect();
        let source: Json = serde_json::from_str(
            &std::env::var("EXPIRY_LANGUAGE_SOURCE_BINDING").expect("actual source binding required"),
        ).expect("source binding JSON");
        for field in ["base_sha", "head_sha", "dirty_diff_sha256"] {
            assert!(!source[field].as_str().expect("source identity required").is_empty());
        }
        assert_eq!(source["producer_argv"], json!(argv), "source binding must match actual argv");
        let mut executable = std::fs::File::open(std::env::current_exe().unwrap()).unwrap();
        let mut hash = Sha256::new();
        let mut buffer = [0; 16384];
        loop {
            let count = executable.read(&mut buffer).unwrap();
            if count == 0 { break; }
            hash.update(&buffer[..count]);
        }
        let receipt = json!({"source": source, "binary": hex_bytes(&hash.finalize()), "argv": argv, "run_id": run_id});
        for (index, entry) in expectations.iter().enumerate() {
            let id = entry["id"].as_str().expect("expectation id required");
            assert!(!expectations[..index].iter().any(|other| other["id"] == id), "duplicate expectation id");
            assert!(entry.get("expected").is_some() && entry.get("error").is_some());
        }
        let document = json!({
            "schema": "container-expiry-session-language-expectations-v1",
            "scenario": scenario, "run_id": run_id, "records": expectations,
        });
        let bytes = serde_json::to_vec_pretty(&document).unwrap();
        let expectations_sha256 = sha256_hex(&bytes);
        let mut file = std::fs::OpenOptions::new().write(true).create_new(true)
            .open(directory.join(format!("{scenario}.expectations.json"))).unwrap();
        file.write_all(&bytes).unwrap();
        file.sync_all().unwrap();
        println!("EXPIRY_LANGUAGE_FREEZE {scenario} {run_id} {expectations_sha256}");
        Some(Self {
            directory, scenario: scenario.into(), run_id, receipt,
            expectations_sha256, expectations, records: Vec::new(),
        })
    }

    /// Exercise the production root, retaining the exact request and reply bytes.
    pub(super) async fn dispatch(
        &mut self, client: &mut Client, id: &str, service: &str, method: &str,
        args: Vec<Value>, kwargs: Vec<(Value, Value)>, bound: bool, bind_params: Option<Value>,
    ) -> CallResult {
        let expected = self.expectations.get(self.records.len()).expect("unexpected capture call");
        assert_eq!(expected["id"], id, "capture order must match frozen expectations");
        let kwargs = Value::Dict(kwargs);
        let request = marshal::dumps(&Value::tuple([Value::Tuple(args.clone()), kwargs.clone()]));
        let session = json!({
            "charid": client.session.int("charid"), "corpid": client.session.int("corpid"),
            "allianceid": client.session.int("allianceid"), "userid": client.session.int("userid"),
            "solarsystemid2": client.session.int("solarsystemid2"),
        });
        let result = crate::services::dispatch(client, &Call {
            request: None, service, method, args: &args, kwargs: &kwargs,
            bound, bind_params: bind_params.as_ref(),
        }).await;
        let (wire, error) = match &result {
            Ok(value) => (marshal::dumps(value), Json::Null),
            Err(CallError::User { msg, dict }) => (
                marshal::dumps(&infinity_service::values::user_error(msg, dict.clone())),
                json!({"kind": "UserError", "message": msg}),
            ),
            Err(CallError::Internal(error)) => {
                // Client owns transport RuntimeError construction; match its wire shape.
                let message = format!("{error:#}");
                let value = Value::Reduce {
                    data: Box::new(Value::tuple([
                        Value::global("exceptions.RuntimeError"), Value::tuple([Value::str(&message)]),
                    ])), list: vec![], dict: vec![],
                };
                (marshal::dumps(&value), json!({"kind": "RuntimeError", "message": message}))
            }
        };
        self.records.push(json!({
            "id": id, "service": service, "method": method,
            "args": args.iter().map(argument).collect::<Vec<_>>(), "kwargs": argument(&kwargs),
            "bound": bound, "bind_params": bind_params.as_ref().map(argument),
            "session": session, "error": error, "receipt": self.receipt,
            "request_hex": hex_bytes(&request), "request_size": request.len(), "request_sha256": sha256_hex(&request),
            "marshal_hex": hex_bytes(&wire), "marshal_size": wire.len(), "marshal_sha256": sha256_hex(&wire),
        }));
        self.save();
        let expected = &self.expectations[self.records.len() - 1];
        assert_eq!(error, expected["error"], "{id} error");
        if let Ok(value) = &result {
            let scalar = match value {
                Value::None => Json::Null,
                Value::Int(value) => json!(value),
                other => panic!("unsupported scalar capture reply: {other:?}"),
            };
            assert_eq!(scalar, expected["expected"], "{id} scalar reply");
        }
        result
    }

    /// Add actual post-operation observations without touching the frozen oracle.
    pub(super) fn facts(&mut self, id: &str, facts: Json) {
        let record = self.records.iter_mut().find(|record| record["id"] == id)
            .expect("captured call required before observations").as_object_mut().unwrap();
        for (key, value) in facts.as_object().expect("observation object") {
            assert!(!record.contains_key(key), "observation cannot replace capture metadata");
            record.insert(key.clone(), value.clone());
        }
        self.save();
    }

    fn save(&self) {
        let document = json!({
            "schema": "container-expiry-session-language-production-capture-v1", "fixture": "real-gameplay",
            "scenario": self.scenario, "run_id": self.run_id, "expectations_sha256": self.expectations_sha256,
            "records": self.records,
        });
        let path = self.directory.join(format!("{}.capture.json", self.scenario));
        let partial = path.with_extension("partial");
        let file = std::fs::File::create(&partial).unwrap();
        serde_json::to_writer_pretty(&file, &document).unwrap();
        file.sync_all().unwrap();
        std::fs::rename(partial, path).unwrap();
    }

    pub(super) fn finish(self) {
        assert_eq!(self.records.len(), self.expectations.len(), "all frozen calls must be captured");
        self.save();
    }
}
