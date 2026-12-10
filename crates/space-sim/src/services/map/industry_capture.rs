//! Actual map dispatch marshal capture with a separately authored, pre-operation
//! oracle. No receipts or execution claims are manufactured here: the external
//! runner attaches source/binary/run provenance after observing this process.
use std::{collections::BTreeMap, io::{Read, Write}, path::PathBuf};
use infinity_core::{hash::{hex_bytes, sha256_hex}, time::filetime_now};
use infinity_service::{call::{Call, CallError}, values::value_field};
use marshal::Value;
use serde_json::{json, Value as Json};
use sha2::{Digest, Sha256};

const TEMPLATE: &str = include_str!("industry_expectations.json");

pub(super) struct Capture {
    pub expected: Json,
    records: Vec<Json>,
    operations: Vec<Json>,
    directory: Option<PathBuf>,
    started: i64,
}

fn bind(value: &mut Json, bindings: &BTreeMap<&str, Json>) {
    if let Some(slot) = value.get("$identity").and_then(Json::as_str) {
        *value = bindings[slot].clone();
    } else {
        match value {
            Json::Array(values) => for value in values { bind(value, bindings); },
            Json::Object(values) => for value in values.values_mut() { bind(value, bindings); },
            _ => (),
        }
    }
}

fn save_new(path: &std::path::Path, bytes: &[u8]) {
    let mut file = std::fs::OpenOptions::new().write(true).create_new(true).open(path).unwrap();
    file.write_all(bytes).unwrap();
    file.sync_all().unwrap();
}

fn input(value: &Json) -> Value {
    match value {
        Json::Null => Value::None,
        Json::Bool(value) => Value::Bool(*value),
        Json::Number(value) => Value::Int(value.as_i64().unwrap()),
        Json::String(value) => Value::str(value),
        Json::Array(values) => Value::list(values.iter().map(input)),
        Json::Object(values) => Value::dict(values.iter().map(|(key, value)| (key, input(value)))),
    }
}

fn plain(value: &Value) -> Json {
    match value {
        Value::None => Json::Null,
        Value::Bool(value) => json!(value),
        Value::Int(value) => json!(value),
        Value::Tuple(values) | Value::List(values) => Json::Array(values.iter().map(plain).collect()),
        Value::Dict(values) => Json::Object(values.iter().map(|(key, value)| (key.as_text().unwrap().into_owned(), plain(value))).collect()),
        _ => json!(value.as_text().expect("capture scalar text").as_ref()),
    }
}

fn rowset(value: &Value) -> Json {
    let Value::Instance(class, _) = value else { panic!("map must return a Rowset") };
    assert_eq!(class.as_text().as_deref(), Some("eve.common.script.sys.rowset.Rowset"));
    json!({"header":plain(value_field(value, "header").unwrap()), "rows":plain(value_field(value, "lines").unwrap())})
}

impl Capture {
    pub fn new(owners: [i64; 2], systems: [i64; 2]) -> Self {
        let started = filetime_now();
        let run = std::env::var("INFINITY_MAP_INDUSTRY_CAPTURE_RUN")
            .unwrap_or_else(|_| format!("map-industry-{}-{started}", std::process::id()));
        assert!(!run.is_empty());
        let bindings = BTreeMap::from([
            ("run", json!(run)), ("owner0", json!(owners[0])), ("owner1", json!(owners[1])),
            ("character0", json!(owners[0])), ("character1", json!(owners[1])),
            ("system0", json!(systems[0])), ("system1", json!(systems[1])),
        ]);
        let mut expected: Json = serde_json::from_str(TEMPLATE).unwrap();
        for (slot, value) in &bindings {
            let rule = &expected["identity_slots"][*slot];
            if rule["kind"] != "run" {
                let value = value.as_i64().unwrap();
                assert!((rule["min"].as_i64().unwrap()..=rule["max"].as_i64().unwrap()).contains(&value));
            }
        }
        bind(&mut expected, &bindings);
        expected["bindings"] = json!(bindings);
        let directory = std::env::var_os("INFINITY_MAP_INDUSTRY_CAPTURE_DIR").map(PathBuf::from);
        if let Some(directory) = &directory {
            std::fs::create_dir_all(directory).unwrap();
            // Immutable before the first InstallJob or map dispatch, never reconstructed from replies.
            save_new(&directory.join("expectations.json"), &serde_json::to_vec_pretty(&expected).unwrap());
        }
        Self { expected, records: vec![], operations: vec![], directory, started }
    }

    pub async fn operation(&mut self, client: &mut crate::client::Client, index: usize, args: &[Value]) -> Value {
        let plan = &self.expected["operations"][index];
        let method = plan["method"].as_str().unwrap();
        let kwargs = Value::Dict(vec![]);
        let request = Value::tuple([Value::tuple(args.iter().cloned()), kwargs.clone()]);
        let request_bytes = marshal::dumps(&request);
        let decoded = marshal::loads(&request_bytes).unwrap();
        let parts = decoded.items().unwrap();
        let call = Call { request: None, service: "industryManager", method,
            args: parts[0].items().unwrap(), kwargs: &parts[1], bound: false, bind_params: None };
        let value = crate::services::dispatch(client, &call).await.unwrap();
        self.operations.push(json!({"id":plan["id"],"method":method,"job_key":plan["job_key"],
            "request_hex":hex_bytes(&request_bytes),"response_hex":hex_bytes(&marshal::dumps(&value)),"outcome":"success"}));
        value
    }

    pub async fn map(&mut self, client: &mut crate::client::Client, index: usize) {
        let request = self.expected["records"][index * 2].clone();
        let expected = self.expected["records"][index * 2 + 1].clone();
        assert_eq!(json!(client.session.int("charid")), request["session"]["charid"]);
        let args = request["value"][0].as_array().unwrap().iter().map(input).collect::<Vec<_>>();
        let kwargs = input(&request["value"][1]);
        let bytes = marshal::dumps(&Value::tuple([Value::tuple(args), kwargs]));
        let decoded = marshal::loads(&bytes).unwrap();
        let pair = decoded.items().unwrap();
        let call = Call { request: None, service: "map", method: "GetIndustryJobsOverLast24Hours",
            args: pair[0].items().unwrap(), kwargs: &pair[1], bound: false, bind_params: None };
        self.record(&request, client, &bytes, None);
        let before = filetime_now();
        let result = crate::services::dispatch(client, &call).await;
        let after = filetime_now();
        let (kind, value, observed) = match result {
            Ok(value) => {
                let decoded = marshal::loads(&marshal::dumps(&value)).unwrap();
                ("response", value, rowset(&decoded))
            }
            Err(CallError::User { msg, dict }) => {
                let value = Value::tuple([Value::str(msg), Value::dict(dict)]);
                let decoded = marshal::loads(&marshal::dumps(&value)).unwrap();
                ("error", value, plain(&decoded))
            }
            Err(error) => panic!("map internal error: {error:?}"),
        };
        self.record(&expected, client, &marshal::dumps(&value), Some((before, after)));
        assert_eq!(kind, expected["kind"].as_str().unwrap());
        assert_eq!(observed, expected["value"], "{}", expected["id"]);
    }

    fn record(&mut self, expected: &Json, client: &crate::client::Client, bytes: &[u8], bounds: Option<(i64, i64)>) {
        self.records.push(json!({"id":expected["id"],"scenario":expected["scenario"],"kind":expected["kind"],
            "service":"map","method":"GetIndustryJobsOverLast24Hours","call_id":expected["call_id"],
            "session":{"charid":client.session.int("charid")},"marshal_hex":hex_bytes(bytes),
            // These bound, rather than impersonate, the private service's single sample.
            "dispatch_sample_bounds":bounds.map(|(before,after)| json!({"before":before,"after":after,
                "cutoff_min":before.saturating_sub(infinity_core::consts::FILETIME_DAY),
                "cutoff_max":after.saturating_sub(infinity_core::consts::FILETIME_DAY)}))}));
    }

    pub fn save(self, jobs: Vec<Json>) {
        if let Some(directory) = self.directory {
            let executable = std::env::current_exe().unwrap();
            let mut binary = std::fs::File::open(&executable).unwrap();
            let mut digest = Sha256::new();
            let mut buffer = [0u8; 64 * 1024];
            loop { let count = binary.read(&mut buffer).unwrap(); if count == 0 { break; } digest.update(&buffer[..count]); }
            let status = std::fs::read_to_string("/proc/self/status").unwrap();
            let ppid = status.lines().find_map(|line| line.strip_prefix("PPid:")).unwrap().trim().parse::<u32>().unwrap();
            save_new(&directory.join("production.json"), &serde_json::to_vec_pretty(&json!({
                "schema":"map-industry-jobs-24h-production-capture-v1","fixture":"real-gameplay",
                "run_id":self.expected["run_id"],"records":self.records,"operations":self.operations,"jobs":jobs,
                "template_sha256":sha256_hex(TEMPLATE.as_bytes()),
                "expectations_sha256":sha256_hex(&std::fs::read(directory.join("expectations.json")).unwrap()),
                "process":{"pid":std::process::id(),"ppid":ppid,"executable":executable,
                    "binary_sha256":hex_bytes(&digest.finalize()),"argv":std::env::args().collect::<Vec<_>>(),
                    "cwd":std::env::current_dir().unwrap(),"started_filetime":self.started,"finished_filetime":filetime_now()}
            })).unwrap());
        }
    }
}
