//! Immutable independent oracles and genuine marshal receipts for FitShips.
//! Mirrors fittingSvc.py and shipfitting/fitting.py; process identity is supplied
//! by the runner and checked against this executable. No observed reply creates
//! expectations, and no client GUI execution is claimed by this producer.
use crate::client::Client;
use infinity_service::call::{Call, CallError};
use marshal::Value;
use serde_json::{json, Value as Json};
use sha2::Digest;
use std::{io::{Read, Write}, path::PathBuf};

pub(super) struct Step {
    pub id: &'static str,
    pub kwargs: Value,
    pub json_kwargs: Json,
    pub expected: Json,
    pub error: Json,
}
fn hex(bytes: &[u8]) -> String { bytes.iter().map(|b| format!("{b:02x}")).collect() }
fn write_new(path: PathBuf, bytes: &[u8]) {
    let mut file = std::fs::OpenOptions::new().write(true).create_new(true).open(path).unwrap();
    file.write_all(bytes).unwrap(); file.sync_all().unwrap();
}
pub(super) struct Capture {
    directory: Option<PathBuf>, scenario: &'static str, run_id: String,
    receipt: Json, digest: String, records: Vec<Json>, count: usize,
}
impl Capture {
    pub fn freeze(scenario: &'static str, steps: &[Step]) -> Self {
        let directory = std::env::var_os("MULTI_SHIP_FITTING_CAPTURE_DIR").map(PathBuf::from);
        let source = directory.as_ref().map(|_| {
            let path = std::env::var_os("MULTI_SHIP_FITTING_SOURCE_JSON").expect("source identity required");
            serde_json::from_slice::<Json>(&std::fs::read(path).unwrap()).unwrap()
        });
        let run_id = source.as_ref().map(|s| s["run_id"].as_str().unwrap().to_owned())
            .unwrap_or_else(|| format!("{scenario}-{}", std::process::id()));
        let receipt = source.map(|source| {
            for (key, size) in [("base_sha", 40), ("head_sha", 40), ("dirty_diff_sha256", 64)] {
                let text = source[key].as_str().unwrap();
                assert_eq!(text.len(), size);
                assert!(text.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)));
            }
            let argv: Vec<_> = std::env::args().collect();
            assert_eq!(source["producer_argv"], json!(argv));
            assert!(source["wip_summary"].is_string()); assert!(source["producer_command"].is_string());
            assert!(!run_id.is_empty());
            let binary = std::env::current_exe().unwrap();
            assert_eq!(PathBuf::from(source["binary_path"].as_str().unwrap()).canonicalize().unwrap(), binary.canonicalize().unwrap());
            assert_eq!(PathBuf::from(&argv[0]).canonicalize().unwrap(), binary.canonicalize().unwrap());
            let mut file = std::fs::File::open(binary).unwrap();
            let mut hash = sha2::Sha256::new(); let mut buffer = [0; 16384];
            loop { let n = file.read(&mut buffer).unwrap(); if n == 0 { break; } hash.update(&buffer[..n]); }
            json!({"source":source,"binary":hex(&hash.finalize()),"argv":argv,"run_id":run_id})
        }).unwrap_or(Json::Null);
        let oracle = json!({"schema":"multi-ship-fitting-expectations-v1","run_id":run_id,"scenario":scenario,"exact":format!("services::fitting::multi_fit::tests::flows::{scenario}"),
            "records":steps.iter().map(|s| json!({"id":s.id,"kwargs":s.json_kwargs,"error":s.error,"expected":s.expected})).collect::<Vec<_>>()});
        let bytes = if let Some(path) = std::env::var_os("MULTI_SHIP_FITTING_EXPECTATIONS_JSON") {
            let bytes = std::fs::read(path).unwrap();
            let supplied: Json = serde_json::from_slice(&bytes).unwrap();
            for key in ["schema","run_id","scenario","exact","records"] { assert_eq!(supplied[key], oracle[key], "independent oracle {key}"); }
            assert!(supplied.as_object().unwrap().keys().all(|k| ["schema","run_id","scenario","exact","records","client"].contains(&k.as_str())));
            bytes
        } else { serde_json::to_vec_pretty(&oracle).unwrap() };
        let digest = infinity_core::hash::sha256_hex(&bytes);
        if let Some(dir) = &directory {
            write_new(dir.join(format!("{scenario}.expectations.json")), &bytes);
            write_new(dir.join(format!("{scenario}.freeze.sha256")), digest.as_bytes());
        }
        Self { directory, scenario, run_id, receipt, digest, records: vec![], count: steps.len() }
    }
    pub async fn call(&mut self, client: &mut Client, step: &Step) -> Value {
        let request = marshal::dumps(&Value::tuple([Value::Tuple(vec![]), step.kwargs.clone()]));
        let result = crate::services::dispatch(client, &Call { request: None, service: "ship", method: "FitShips",
            args: &[], kwargs: &step.kwargs, bound: true, bind_params: None }).await;
        let (wire, error) = match result {
            Ok(value) => (value, Json::Null),
            Err(CallError::User { msg, dict }) => {
                let params: serde_json::Map<String, Json> = dict.iter().map(|(k,v)| (k.clone(), match v {
                    Value::Unicode(s) => json!(s), Value::Bytes(s) => json!(std::str::from_utf8(s).unwrap()), Value::Int(i) => json!(i),
                    _ => panic!("unsupported refusal parameter {v:?}"),
                })).collect();
                let error = json!({"kind":"UserError","message":msg,"params":params});
                (infinity_service::values::user_error(&msg, dict), error)
            }
            Err(CallError::Internal(error)) => panic!("{} internal error: {error:#}", step.id),
        };
        let bytes = marshal::dumps(&wire);
        self.records.push(json!({"id":step.id,"service":"ship","method":"FitShips","args":[],"kwargs":step.json_kwargs,
            "receipt":self.receipt,"request_hex":hex(&request),"request_size":request.len(),"request_sha256":infinity_core::hash::sha256_hex(&request),
            "marshal_hex":hex(&bytes),"marshal_size":bytes.len(),"marshal_sha256":infinity_core::hash::sha256_hex(&bytes),"error":error}));
        self.save(); assert_eq!(error, step.error, "{} refusal", step.id);
        if error.is_null() {
            let decoded = marshal::loads(&bytes).unwrap();
            match step.expected["kind"].as_str().unwrap() {
                "none" => assert_eq!(decoded, Value::None),
                "shortage" => {
                    let missing = step.expected["missing"].as_array().unwrap().iter().map(|pair|
                        Value::tuple([Value::Int(pair[0].as_i64().unwrap()), Value::Int(pair[1].as_i64().unwrap())]));
                    let failed = step.expected["failedShipID"].as_i64().map(Value::Int).unwrap_or(Value::None);
                    assert_eq!(decoded, Value::tuple([Value::list(missing), failed]), "{} exact shortage tuple", step.id);
                }
                kind => panic!("unknown oracle kind {kind}"),
            }
        }
        wire
    }
    fn save(&self) {
        let Some(dir) = &self.directory else { return; };
        let value = json!({"schema":"multi-ship-fitting-production-capture-v1","run_id":self.run_id,"scenario":self.scenario,
            "expectations_sha256":self.digest,"first_action":{"sequence":1,"expectations_sha256":self.digest},"records":self.records});
        let path = dir.join(format!("{}.capture.json", self.scenario));
        let partial = path.with_extension("partial");
        let file = std::fs::File::create(&partial).unwrap();
        serde_json::to_writer_pretty(&file, &value).unwrap(); file.sync_all().unwrap();
        std::fs::rename(partial, path).unwrap();
    }
    pub fn finish(self) { assert_eq!(self.records.len(), self.count); self.save(); }
}
