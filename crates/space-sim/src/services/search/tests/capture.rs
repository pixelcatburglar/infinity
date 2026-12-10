//! Frozen fixture oracles and raw marshal receipts for the real search dispatcher.
//! Mirrors searchUtil/searchOld consumers; reads only authored expectations and
//! the live process identity. No response is used to manufacture an expectation.
use crate::client::Client;
use infinity_service::call::{Call, CallError};
use marshal::Value;
use serde_json::{json, Value as Json};
use sha2::Digest;
use std::{io::{Read, Write}, path::PathBuf};

pub(super) struct Step {
    pub id: String,
    pub method: String,
    pub args: Vec<Value>,
    pub kwargs: Value,
    pub expected: Json,
    pub error: Json,
}
impl Step {
    pub fn query(id: impl Into<String>, text: &str, groups: &[i64], exact: i64, expected: Json) -> Self {
        Self { id: id.into(), method: "Query".into(),
            args: vec![Value::unicode(text), Value::list(groups.iter().copied().map(Value::Int)), Value::Int(exact)],
            kwargs: Value::Dict(vec![]), expected, error: Json::Null }
    }
    pub fn quick(mut self, id: impl Into<String>, expected: Json) -> Self {
        self.id = id.into(); self.method = "QuickQuery".into(); self.expected = expected; self
    }
    pub fn keywords(mut self, exact: i64, hide_npc: bool, only_alt: bool) -> Self {
        self.args.truncate(2);
        self.kwargs = Value::dict([("exact", Value::Int(exact)), ("hideNPC", Value::Bool(hide_npc)), ("onlyAltName", Value::Bool(only_alt))]);
        self
    }
}

pub(super) fn primitive(value: &Value) -> Json {
    match value {
        Value::None => Json::Null,
        Value::Int(v) => json!(v), Value::Bool(v) => json!(v),
        Value::Unicode(v) => json!(v),
        Value::Bytes(v) => json!(std::str::from_utf8(v).unwrap()),
        Value::List(v) | Value::Tuple(v) => json!(v.iter().map(primitive).collect::<Vec<_>>()),
        Value::Dict(v) => Json::Object(v.iter().map(|(k,v)| (k.as_text().unwrap().into_owned(), primitive(v))).collect()),
        other => panic!("non-primitive search input: {other:?}"),
    }
}
fn result(method: &str, value: &Value) -> Json {
    fn ids(value: &Value) -> Json {
        let Value::List(items) = value else { panic!("search IDs must be a native list: {value:?}") };
        let ids: Vec<i64> = items.iter().map(|v| match v { Value::Int(id) if *id > 0 => *id, _ => panic!("non-integer search ID: {v:?}") }).collect();
        assert!(ids.windows(2).all(|pair| pair[0] < pair[1]), "IDs must be sorted and deduplicated");
        json!(ids)
    }
    if method == "QuickQuery" { return ids(value); }
    let Value::Dict(groups) = value else { panic!("Query must be a native dict: {value:?}") };
    let mut projected: Vec<(i64, Json)> = groups.iter().map(|(key, values)| {
        let Value::Int(group) = key else { panic!("Query key is not an integer: {key:?}") };
        (*group, ids(values))
    }).collect();
    projected.sort_by_key(|(group,_)| *group);
    assert!(projected.windows(2).all(|pair|pair[0].0 < pair[1].0));
    assert!(projected.iter().map(|(_,v)|v.as_array().unwrap().len()).sum::<usize>() <= 500);
    json!(projected)
}
fn hex(bytes: &[u8]) -> String { bytes.iter().map(|b|format!("{b:02x}")).collect() }
fn write_new(path: PathBuf, bytes: &[u8]) {
    let mut file = std::fs::OpenOptions::new().write(true).create_new(true).open(path).unwrap();
    file.write_all(bytes).unwrap(); file.sync_all().unwrap();
}

pub(super) struct Capture {
    directory: Option<PathBuf>, scenario: &'static str, run_id: String,
    receipt: Json, expectations_sha256: String, records: Vec<Json>, count: usize,
}
impl Capture {
    pub fn freeze(scenario: &'static str, steps: &[Step]) -> Self {
        Self::freeze_with_metadata(scenario, steps, Json::Null)
    }
    pub fn freeze_with_metadata(scenario: &'static str, steps: &[Step], metadata: Json) -> Self {
        let directory = std::env::var_os("UNIVERSAL_SEARCH_CAPTURE_DIR").map(PathBuf::from);
        let source = directory.as_ref().map(|_| {
            let path = std::env::var_os("UNIVERSAL_SEARCH_SOURCE_JSON").expect("source JSON path required");
            serde_json::from_slice::<Json>(&std::fs::read(path).unwrap()).unwrap()
        });
        let run_id = source.as_ref().map(|s|s["run_id"].as_str().unwrap().to_owned())
            .unwrap_or_else(||format!("{scenario}-{}",std::process::id()));
        let receipt = source.map(|source| {
            for (key, size) in [("base_sha",40), ("head_sha",40), ("dirty_diff_sha256",64)] {
                let text = source[key].as_str().unwrap();
                assert_eq!(text.len(), size);
                assert!(text.bytes().all(|b|b.is_ascii_digit() || (b'a'..=b'f').contains(&b)));
            }
            let argv: Vec<_> = std::env::args().collect();
            assert_eq!(source["producer_argv"], json!(argv));
            assert!(source["wip_summary"].is_string());
            assert!(source["producer_command"].is_string());
            assert!(source["dirty"].is_boolean());
            assert!(!run_id.is_empty());
            let binary = std::env::current_exe().unwrap();
            assert_eq!(PathBuf::from(source["binary_path"].as_str().unwrap()).canonicalize().unwrap(), binary.canonicalize().unwrap());
            assert_eq!(PathBuf::from(&argv[0]).canonicalize().unwrap(), binary.canonicalize().unwrap());
            let mut file = std::fs::File::open(binary).unwrap();
            let mut hash = sha2::Sha256::new(); let mut buffer = [0; 16384];
            loop { let n = file.read(&mut buffer).unwrap(); if n == 0 { break; } hash.update(&buffer[..n]); }
            json!({"source":source,"binary":hex(&hash.finalize()),"argv":argv,"run_id":run_id})
        }).unwrap_or(Json::Null);
        let oracle = json!({"schema":"universal-search-expectations-v1","scenario":scenario,"run_id":run_id,"metadata":metadata,
            "records":steps.iter().map(|s| {
                let mut row = json!({"id":s.id,"error":s.error});
                if s.error.is_null() { row["expected"] = s.expected.clone(); }
                row
            }).collect::<Vec<_>>()});
        // An operator-supplied oracle is read and checked before the first RPC.
        let bytes = if let Some(path) = std::env::var_os("UNIVERSAL_SEARCH_EXPECTATIONS_JSON") {
            let bytes = std::fs::read(path).unwrap();
            let supplied: Json = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(supplied["schema"],oracle["schema"]);
            assert_eq!(supplied["scenario"],oracle["scenario"]);
            assert_eq!(supplied["run_id"],oracle["run_id"]);
            assert_eq!(supplied["metadata"], oracle["metadata"]);
            let rows = supplied["records"].as_array().unwrap();
            assert_eq!(rows.len(), steps.len());
            for (row, step) in rows.iter().zip(steps) {
                assert_eq!(row["id"], step.id); assert_eq!(row["error"], step.error);
                if step.error.is_null() { assert_eq!(row["expected"], step.expected); }
            }
            bytes
        } else { serde_json::to_vec_pretty(&oracle).unwrap() };
        let expectations_sha256 = infinity_core::hash::sha256_hex(&bytes);
        if let Some(dir) = &directory {
            write_new(dir.join(format!("{scenario}.expectations.json")), &bytes);
            write_new(dir.join(format!("{scenario}.freeze.sha256")), expectations_sha256.as_bytes());
            println!("UNIVERSAL_SEARCH_FREEZE {scenario} {run_id} {expectations_sha256}");
        }
        Self { directory, scenario, run_id, receipt, expectations_sha256, records: vec![], count: steps.len() }
    }
    pub async fn call(&mut self, client: &mut Client, step: &Step) {
        let request = marshal::dumps(&Value::tuple([Value::Tuple(step.args.clone()), step.kwargs.clone()]));
        let reply = crate::services::dispatch(client, &Call { request: None, service: "search", method: &step.method,
            args: &step.args, kwargs: &step.kwargs, bound: false, bind_params: None }).await;
        let (wire, error) = match reply {
            Ok(value) => (value, Json::Null),
            Err(CallError::User { msg, dict }) => {
                let params = Json::Object(dict.iter().map(|(k,v)|(k.clone(),primitive(v))).collect());
                let error = json!({"kind":"UserError","message":msg,"params":params});
                (infinity_service::values::user_error(&msg, dict), error)
            }
            Err(CallError::Internal(error)) => panic!("{} internal error: {error:#}",step.id),
        };
        let bytes = marshal::dumps(&wire);
        self.records.push(json!({"id":step.id,"service":"search","method":step.method,
            "args":step.args.iter().map(primitive).collect::<Vec<_>>(),"kwargs":primitive(&step.kwargs),
            "request_hex":hex(&request),"request_size":request.len(),"request_sha256":infinity_core::hash::sha256_hex(&request),
            "marshal_hex":hex(&bytes),"marshal_size":bytes.len(),"marshal_sha256":infinity_core::hash::sha256_hex(&bytes),
            "error":error,"receipt":self.receipt}));
        self.save();
        assert_eq!(error,step.error,"{} UserError",step.id);
        if error.is_null() {
            let decoded = marshal::loads(&bytes).unwrap();
            assert_eq!(result(&step.method, &decoded),step.expected,"{} native shape and complete reply",step.id);
        }
    }
    fn save(&self) {
        let Some(dir) = &self.directory else { return; };
        let value = json!({"schema":"universal-search-production-capture-v1","scenario":self.scenario,
            "run_id":self.run_id,"expectations_sha256":self.expectations_sha256,"records":self.records});
        let path = dir.join(format!("{}.capture.json",self.scenario));
        let partial = path.with_extension("partial");
        let file = std::fs::File::create(&partial).unwrap();
        serde_json::to_writer_pretty(&file,&value).unwrap(); file.sync_all().unwrap();
        std::fs::rename(partial,path).unwrap();
    }
    pub fn finish(&self) { assert_eq!(self.records.len(),self.count); self.save(); }
}
