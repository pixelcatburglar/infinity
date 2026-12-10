//! Raw root-dispatch receipts and independently frozen read-model expectations.
//! Mirrors the existing rapid-licence capture convention. Sources are authored
//! fixture state and the real durable kill settlement, never response-derived.
//! Transport RuntimeError construction stays local because Client owns its private
//! packet path; UserError uses the shared production serializer.
use crate::client::Client;
use infinity_service::call::{Call, CallError};
use marshal::Value;
use serde_json::{json, Value as Json};
use sha2::Digest;
use std::{io::{Read, Write}, path::PathBuf};

pub(super) fn project(value: &Value) -> Json {
    match value {
        Value::None => Json::Null,
        Value::Bool(v) => json!(v), Value::Int(v) => json!(v), Value::Float(v) => json!(v),
        Value::Bytes(v) => json!(std::str::from_utf8(v).unwrap()),
        Value::Unicode(v) => json!(v),
        Value::List(v) | Value::Tuple(v) => Json::Array(v.iter().map(project).collect()),
        // Native acceptance must prove these keys are integers before projecting them.
        Value::Dict(v) => Json::Object(v.iter().map(|(k,v)| (k.as_text().map(|s|s.into_owned()).unwrap_or_else(||k.as_int().unwrap().to_string()), project(v))).collect()),
        Value::Instance(_, fields) => project(fields),
        Value::NewObj { data, list, dict } => {
            assert!(list.is_empty() && dict.is_empty());
            let outer = data.items().unwrap();
            assert_eq!(outer.len(),1);
            let args = outer[0].items().unwrap();
            let Value::Global(class) = &args[0] else { panic!("paperdoll row callable") };
            let length = match class.as_str() {
                "eve.common.script.paperDoll.paperDollDefinitions.SculptingRow" => 5,
                "eve.common.script.paperDoll.paperDollDefinitions.ModifierRow" => 4,
                _ => panic!("unsupported paperdoll row"),
            };
            assert_eq!(args.len(),length);
            Json::Array(args[1..].iter().map(project).collect())
        }
        Value::Reduce { data, .. } => {
            let fields = data.items().unwrap();
            assert_eq!(fields[0], Value::global("datetime.datetime"));
            json!({"datetime":fields[1].items().unwrap().iter().map(project).collect::<Vec<_>>()})
        }
        other => panic!("unsupported read-model value: {other:?}"),
    }
}
fn hex(bytes: &[u8]) -> String { bytes.iter().map(|b|format!("{b:02x}")).collect() }
pub(super) struct Step {
    pub id: &'static str, pub service: &'static str, pub method: &'static str,
    pub args: Vec<Value>, pub expected: Json, pub error: Json,
}
impl Step {
    pub(super) fn ok(id: &'static str, service: &'static str, method: &'static str, args: Vec<Value>, expected: Json) -> Self {
        Self { id, service, method, args, expected, error: Json::Null }
    }
    pub(super) fn refusal(id: &'static str, service: &'static str, method: &'static str, args: Vec<Value>, kind: &str, message: &str) -> Self {
        Self { id, service, method, args, expected: Json::Null, error: json!({"kind":kind,"message":message}) }
    }
}
pub(super) struct Capture {
    directory: Option<PathBuf>, scenario: &'static str, run_id: String,
    receipt: Json, expectations_sha256: String, records: Vec<Json>, count: usize,
}
impl Capture {
    pub(super) fn freeze(scenario: &'static str, steps: &[Step]) -> Self {
        let directory = std::env::var_os("CHARACTER_READ_MODELS_CAPTURE_DIR").map(PathBuf::from);
        let run_id = std::env::var("CHARACTER_READ_MODELS_RUN_ID").unwrap_or_else(|_|format!("{scenario}-{}",std::process::id()));
        let argv: Vec<_> = std::env::args().collect();
        let receipt = if directory.is_some() {
            let source: Json = serde_json::from_str(&std::env::var("CHARACTER_READ_MODELS_SOURCE_BINDING").expect("actual source binding required")).unwrap();
            assert_eq!(source["producer_argv"], json!(argv));
            let mut file = std::fs::File::open(std::env::current_exe().unwrap()).unwrap();
            let mut hash = sha2::Sha256::new(); let mut buffer = [0; 16384];
            loop { let n = file.read(&mut buffer).unwrap(); if n == 0 { break; } hash.update(&buffer[..n]); }
            json!({"source":source,"binary":hex(&hash.finalize()),"run_id":run_id,"argv":argv})
        } else { Json::Null };
        let expectations = json!({"schema":"character-read-models-expectations-v1","scenario":scenario,"run_id":run_id,"records":steps.iter().map(|s|json!({"id":s.id,"expected":s.expected,"error":s.error})).collect::<Vec<_>>()});
        let bytes = serde_json::to_vec_pretty(&expectations).unwrap();
        let expectations_sha256 = infinity_core::hash::sha256_hex(&bytes);
        if let Some(dir) = &directory {
            let mut file = std::fs::OpenOptions::new().write(true).create_new(true).open(dir.join(format!("{scenario}.expectations.json"))).unwrap();
            file.write_all(&bytes).unwrap(); file.sync_all().unwrap();
            println!("CHARACTER_READ_MODELS_FREEZE {scenario} {run_id} {expectations_sha256}");
        }
        Self { directory, scenario, run_id, receipt, expectations_sha256, records: vec![], count: steps.len() }
    }
    pub(super) async fn call(&mut self, client: &mut Client, step: &Step) {
        let kwargs = Value::Dict(vec![]);
        let request = marshal::dumps(&Value::tuple([Value::Tuple(step.args.clone()), kwargs.clone()]));
        let session = json!({"charid":client.session.int("charid"),"corpid":client.session.int("corpid"),"allianceid":client.session.int("allianceid")});
        let result = crate::services::dispatch(client, &Call {request:None,service:step.service,method:step.method,args:&step.args,kwargs:&kwargs,bound:false,bind_params:None}).await;
        let (wire, error) = match result {
            Ok(value) => (value, Json::Null),
            Err(CallError::User {msg,dict}) => (infinity_service::values::user_error(&msg,dict),json!({"kind":"UserError","message":msg})),
            Err(CallError::Internal(error)) => {
                let message = format!("{error:#}");
                (Value::Reduce {data:Box::new(Value::tuple([Value::global("exceptions.RuntimeError"),Value::tuple([Value::str(&message)])])),list:vec![],dict:vec![]},json!({"kind":"RuntimeError","message":message}))
            }
        };
        let bytes = marshal::dumps(&wire);
        self.records.push(json!({"id":step.id,"service":step.service,"method":step.method,"args":step.args.iter().map(project).collect::<Vec<_>>(),"kwargs":{},"session":session,"request_hex":hex(&request),"request_size":request.len(),"request_sha256":infinity_core::hash::sha256_hex(&request),"marshal_hex":hex(&bytes),"marshal_size":bytes.len(),"marshal_sha256":infinity_core::hash::sha256_hex(&bytes),"error":error,"receipt":self.receipt}));
        self.save();
        assert_eq!(error,step.error,"{} error",step.id);
        if error.is_null() { assert_eq!(project(&wire),step.expected,"{} complete semantic reply",step.id); }
    }
    fn save(&self) {
        let Some(dir) = &self.directory else { return; };
        let value = json!({"schema":"character-read-models-production-capture-v1","fixture":"real-gameplay","scenario":self.scenario,"run_id":self.run_id,"expectations_sha256":self.expectations_sha256,"records":self.records});
        let path = dir.join(format!("{}.capture.json",self.scenario));
        let partial = path.with_extension("partial");
        let file = std::fs::File::create(&partial).unwrap();
        serde_json::to_writer_pretty(&file,&value).unwrap(); file.sync_all().unwrap();
        std::fs::rename(partial,path).unwrap();
    }
    pub(super) fn finish(&self) { assert_eq!(self.records.len(),self.count); self.save(); }
}
