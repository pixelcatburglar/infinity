//! Feature-local raw root-dispatch captures with an immutable pre-operation oracle.
//! Reuses the existing semantic projection; capture receipts are supplied by the runner.
use crate::client::Client;
use infinity_service::call::{Call, CallError};
use marshal::Value;
use serde_json::{Value as Json, json};
use crate::services::settings_sharing::overview_tests::capture::project;

pub(in crate::services) struct Step {
    pub id: &'static str,
    pub service: &'static str,
    pub method: &'static str,
    pub args: Vec<Value>,
    pub kwargs: Value,
    pub expected: Value,
    pub error: bool,
    pub coverage: Vec<&'static str>,
}

pub(in crate::services) struct Capture {
    scenario: &'static str,
    directory: Option<std::path::PathBuf>,
    run_id: String,
    session: Json,
    receipt: Json,
    records: Vec<Json>,
}

impl Capture {
    pub fn freeze(scenario: &'static str, client: &Client, steps: &[Step]) -> Self {
        let directory = std::env::var_os("DUNGEON_CATALOG_CAPTURE_DIR").map(std::path::PathBuf::from);
        let run_id = if directory.is_some() { std::env::var("DUNGEON_CATALOG_RUN_ID").expect("actual run ID") } else { scenario.into() };
        let receipt: Json = if directory.is_some() {
            serde_json::from_str(&std::env::var("DUNGEON_CATALOG_RECEIPT").expect("actual source/binary/run receipt")).unwrap()
        } else { Json::Null };
        if directory.is_some() {
            for field in ["base_sha", "head_sha", "wip_summary", "manifest_sha256", "producer_command"] {
                assert!(!receipt["source"][field].as_str().unwrap().is_empty());
            }
            assert!(receipt["source"]["dirty"].is_boolean());
            assert!(!receipt["binary"].as_str().unwrap().is_empty());
            assert_eq!(receipt["run"].as_str(), Some(run_id.as_str()));
        }
        let capture = Self { scenario, directory, run_id, session: json!({"userid":client.login.user_id,"charid":client.session.int("charid")}), receipt, records: vec![] };
        let mut records = vec![];
        for step in steps {
            for (kind, value) in [("request", json!([step.args.iter().map(project).collect::<Vec<_>>(), project(&step.kwargs)])),
                (if step.error { "error" } else { "response" }, if step.method == "GetConstellationLPData" {
                    json!({"header":["solarSystemID"],"lines":[]})
                } else { project(&step.expected) })] {
                let mut record = capture.metadata(step, kind);
                record["value"] = value;
                records.push(record);
            }
        }
        let oracle = json!({"schema":"dungeon-catalog-compat-expectations-v1","run_id":capture.run_id,"scenario":scenario,
            "authority":"resident startup SDE and independent client-contract expectations frozen before root dispatch",
            "freeze":{"before_operations":true},"records":records});
        if let Some(directory) = &capture.directory {
            let bytes = serde_json::to_vec_pretty(&oracle).unwrap();
            use std::io::Write;
            let mut file = std::fs::OpenOptions::new().write(true).create_new(true).open(directory.join(format!("{scenario}-expectations.json"))).unwrap();
            file.write_all(&bytes).unwrap();
            eprintln!("dungeon catalogue FREEZE scenario={scenario} sha256={}", infinity_core::hash::sha256_hex(&bytes));
        }
        capture
    }

    fn metadata(&self, step: &Step, kind: &str) -> Json {
        json!({"id":format!("{}-{kind}",step.id),"scenario":self.scenario,"kind":kind,"service":step.service,"method":step.method,
            "call_id":step.id,"session":self.session,"coverage":step.coverage})
    }

    fn record(&mut self, step: &Step, kind: &str, value: &Value) {
        let mut record = self.metadata(step, kind);
        record["marshal_hex"] = json!(marshal::dumps(value).iter().map(|byte| format!("{byte:02x}")).collect::<String>());
        record["receipt"] = self.receipt.clone();
        self.records.push(record);
    }

    pub async fn run(mut self, client: &mut Client, steps: &[Step]) {
        let session: Vec<_> = client.session.attributes().map(|(k,v)| (k.to_owned(),v.clone())).collect();
        for step in steps {
            self.record(step, "request", &Value::tuple([Value::Tuple(step.args.clone()), step.kwargs.clone()]));
            let result = crate::services::dispatch(client, &Call { request: None, service: step.service, method: step.method,
                args: &step.args, kwargs: &step.kwargs, bound: false, bind_params: None }).await;
            let (kind, value) = match result {
                Ok(value) => ("response", value),
                Err(CallError::User { msg, dict }) => ("error", Value::tuple([Value::str(msg), Value::dict(dict)])),
                Err(error) => panic!("unexpected root dispatch error: {error:?}"),
            };
            self.record(step, kind, &value);
            self.save();
            assert_eq!(kind, if step.error { "error" } else { "response" }, "{}", step.id);
            assert_eq!(value, step.expected, "{}", step.id);
            assert_eq!(marshal::loads(&marshal::dumps(&value)).unwrap(), value);
            assert_eq!(client.session.attributes().map(|(k,v)| (k.to_owned(),v.clone())).collect::<Vec<_>>(), session);
            assert!(client.outbox.is_empty());
        }
    }

    fn save(&self) {
        if let Some(directory) = &self.directory {
            let capture = json!({"schema":"dungeon-catalog-compat-production-capture-v1","fixture":"real-gameplay",
                "run_id":self.run_id,"scenario":self.scenario,"records":self.records});
            let file = std::fs::File::create(directory.join(format!("{}-capture.json",self.scenario))).unwrap();
            serde_json::to_writer_pretty(file,&capture).unwrap();
        }
    }
}
