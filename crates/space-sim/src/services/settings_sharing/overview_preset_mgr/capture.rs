//! Optional real-dispatch captures and pre-operation semantic oracles.
use crate::client::Client;
use infinity_service::call::{Call, CallError, CallResult};
use marshal::Value;
use serde_json::{Value as Json, json};

pub(crate) fn project(value: &Value) -> Json {
    match value {
        Value::None => Json::Null,
        Value::Bool(value) => json!(value),
        Value::Int(value) => json!(value),
        Value::Float(value) => json!(value),
        Value::Bytes(value) => json!(std::str::from_utf8(value).unwrap()),
        Value::Unicode(value) => json!(value),
        Value::List(values) | Value::Tuple(values) => Json::Array(values.iter().map(project).collect()),
        Value::Dict(entries) => Json::Object(entries.iter().map(|(key, value)| (key.as_text().unwrap().into_owned(), project(value))).collect()),
        Value::Instance(_, fields) => project(fields),
        _ => panic!("unsupported oracle value"),
    }
}

pub(crate) struct Step {
    pub id: &'static str,
    pub service: &'static str,
    pub method: &'static str,
    pub args: Vec<Value>,
    pub expected: Value,
    pub coverage: &'static str,
    pub overview_data: Option<Json>,
}
/// An allocated link ID, bound only after the real store completes.
pub(crate) const LINK_SLOT: i64 = -1;


pub(crate) struct Capture {
    scenario: &'static str,
    directory: Option<std::path::PathBuf>,
    oracle: Json,
    actual: Json,
}

impl Capture {
    pub fn new(scenario: &'static str) -> Self {
        let directory = std::env::var_os("CACHE_OVERVIEW_CAPTURE_DIR").map(std::path::PathBuf::from);
        let run_id = if directory.is_some() {
            std::env::var("CACHE_OVERVIEW_RUN_ID").expect("real capture run ID required")
        } else { scenario.to_owned() };
        let source = if directory.is_some() {
            serde_json::from_str::<Json>(&std::env::var("CACHE_OVERVIEW_SOURCE_RECEIPT").expect("real source receipt required")).expect("source receipt JSON")
        } else { Json::Null };
        Self {
            scenario, directory,
            oracle: json!({"schema":"cache-version-and-overview-presets-expectations-v1","authority":"independent authored scenario before dispatch","freeze":{"before_operations":true},"run_id":{"$identity":"run"},"identity_slots":{"run":{"kind":"run"}},"bindings":{"run":run_id},"records":[],"row_counts":[]}),
            actual: json!({"schema":"cache-version-and-overview-presets-production-capture-v1","fixture":"real-gameplay","run_id":run_id,"records":[],"row_counts":[],"receipt":{"source":source}}),
        }
    }

    fn metadata(&self, client: &Client, step: &Step, kind: &str) -> Json {
        json!({"id":format!("{}-{kind}",step.id),"scenario":self.scenario,"kind":kind,"service":step.service,"method":step.method,"call_id":step.id,"session":{"userid":client.login.user_id,"charid":client.session.int("charid")},"coverage":if kind == "request" { vec![] } else { vec![step.coverage] }})
    }

    // Callers freeze all steps before the first operation; only allocated IDs
    // may subsequently be bound. Semantic expected values never read replies.
    pub fn freeze(&mut self, client: &Client, step: &Step) {
        for (kind, value) in [("request", json!([step.args.iter().map(project).collect::<Vec<_>>(), {}])), (if matches!(&step.expected, Value::Tuple(values) if values.first().is_some_and(|value| value.as_text().is_some_and(|text| text == "CustomNotify"))) { "error" } else { "response" }, project(&step.expected))] {
            let mut record = self.metadata(client, step, kind);
            for (field, prefix, value) in [("userid", "user", Some(client.login.user_id)), ("charid", "character", client.session.int("charid"))] {
                if let Some(value) = value.filter(|value| *value > 0) {
                    let prefix = format!("{prefix}_");
                    let bindings = self.oracle["bindings"].as_object().unwrap();
                    let slot = bindings.iter().find(|(name, bound)| name.starts_with(&prefix) && bound.as_i64() == Some(value))
                        .map(|(name, _)| name.clone())
                        .unwrap_or_else(|| format!("{prefix}{}", bindings.keys().filter(|name| name.starts_with(&prefix)).count()));
                    self.oracle["identity_slots"][&slot] = json!({"kind":field,"min":1,"max":i64::MAX});
                    self.oracle["bindings"][&slot] = json!(value);
                    record["session"][field] = json!({"$identity":slot});
                }
            }
            record["value"] = value;
            if kind == "response" && step.method == "StoreLinkAndGetID" {
                record["value"] = json!({"hashvalue":project(&step.expected)["hashvalue"],"sqID":{"$identity":"overview_sq"}});
                self.oracle["identity_slots"]["overview_sq"] = json!({"kind":"sqID","min":1,"max":i64::MAX});
            }
            if kind == "request" && record["value"][0][0][1] == json!(LINK_SLOT) {
                self.oracle["identity_slots"]["overview_sq"] = json!({"kind":"sqID","min":1,"max":i64::MAX});
                record["value"][0][0][1] = json!({"$identity":"overview_sq"});
            }
            if kind == "response" { if let Some(data) = &step.overview_data { record["overview_data"] = data.clone(); } }
            self.oracle["records"].as_array_mut().unwrap().push(record);
            if kind == "error" {
                self.oracle["row_counts"].as_array_mut().unwrap().push(json!({"id":format!("{}-error",step.id),"before":1,"after":1}));
            }
        }
        self.save();
    }

    pub async fn rpc(&mut self, client: &mut Client, step: &Step) -> CallResult {
        let kwargs = Value::dict([] as [(&str, Value); 0]);
        self.record(client, step, "request", &Value::tuple([Value::Tuple(step.args.clone()), kwargs.clone()]));
        let result = crate::services::dispatch(client, &Call { request: None, service: step.service, method: step.method, args: &step.args, kwargs: &kwargs, bound: false, bind_params: None }).await;
        match &result {
            Ok(value) => self.record(client, step, "response", value),
            Err(CallError::User { msg, dict }) => self.record(client, step, "error", &Value::tuple([Value::str(msg), Value::dict(dict.clone())])),
            Err(error) => {
                let mut record = self.metadata(client, step, "error");
                record["dispatch_error_debug"] = json!(format!("{error:?}"));
                record["receipt"] = self.actual["receipt"].clone();
                self.actual["records"].as_array_mut().unwrap().push(record);
                self.save();
            }
        }
        result
    }

    fn record(&mut self, client: &Client, step: &Step, kind: &str, value: &Value) {
        let mut record = self.metadata(client, step, kind);
        record["marshal_hex"] = json!(marshal::dumps(value).iter().map(|byte| format!("{byte:02x}")).collect::<String>());
        record["receipt"] = self.actual["receipt"].clone();
        self.actual["records"].as_array_mut().unwrap().push(record);
        self.save();
    }

    pub fn row_count(&mut self, id: &str, before: i64, after: i64) {
        self.actual["row_counts"].as_array_mut().unwrap().push(json!({"id":format!("{id}-error"),"before":before,"after":after}));
        self.save();
    }
    pub fn bind_link(&mut self, sq_id: i64) {
        self.oracle["bindings"]["overview_sq"] = json!(sq_id);
        self.save();
    }


    fn save(&self) {
        let Some(directory) = &self.directory else { return; };
        for (suffix, value) in [("production", &self.actual), ("expectations", &self.oracle)] {
            let file = std::fs::File::create(directory.join(format!("{}-{suffix}.json",self.scenario))).expect("create capture");
            serde_json::to_writer_pretty(file, &self.resolved(value)).expect("write capture");
        }
        let file = std::fs::File::create(directory.join(format!("{}-template.json", self.scenario))).expect("create frozen template");
        let mut template = self.oracle.clone();
        template["bindings"] = json!({});
        serde_json::to_writer_pretty(file, &template).expect("write frozen template");
    }

    fn resolved(&self, value: &Json) -> Json {
        match value {
            Json::Object(entries) if entries.len() == 1 && entries.contains_key("$identity") => {
                self.oracle["bindings"][entries["$identity"].as_str().unwrap()].clone()
            }
            Json::Object(entries) => Json::Object(entries.iter().map(|(key, value)| (key.clone(), self.resolved(value))).collect()),
            Json::Array(values) => Json::Array(values.iter().map(|value| self.resolved(value)).collect()),
            value => value.clone(),
        }
    }
}
