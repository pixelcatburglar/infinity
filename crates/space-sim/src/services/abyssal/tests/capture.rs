//! Per-call immutable expectations and original root-dispatch bytes.
//! Dynamic identities come from independent persisted pre-call observations.
use std::{collections::BTreeSet, io::Write, path::PathBuf};
use crate::client::Client;
use infinity_service::call::{Call, CallError};
use marshal::Value;
use serde_json::{Value as Json, json};
use crate::services::settings_sharing::overview_tests::capture::project;

pub(super) struct Step {
    pub id: String,
    pub service: &'static str,
    pub method: &'static str,
    pub args: Vec<Value>,
    pub expected: Value,
    pub error: bool,
    pub coverage: Vec<&'static str>,
}

pub(super) struct Capture {
    scenario: &'static str,
    directory: PathBuf,
    run: String,
    receipt: Json,
    records: Vec<Json>,
    shards: Vec<Json>,
    calls: BTreeSet<String>,
}

impl Capture {
    pub fn new(scenario: &'static str) -> Self {
        assert!(matches!(scenario, "success" | "loss_offline" | "evacuation"));
        let directory = PathBuf::from(std::env::var_os("ABYSSAL_CAPTURE_DIR").expect("capture directory"));
        let run = std::env::var("ABYSSAL_RUN_ID").expect("actual run identity");
        let receipt=receipt("ABYSSAL_RECEIPT");
        assert_eq!(receipt["run"].as_str(), Some(run.as_str()));
        Self { scenario, directory, run, receipt, records: vec![], shards: vec![], calls: BTreeSet::new() }
    }

    fn metadata(&self, step: &Step, client: &Client, kind: &str) -> Json {
        json!({"id":format!("{}-{kind}",step.id),"scenario":self.scenario,"kind":kind,
            "service":step.service,"method":step.method,"call_id":step.id,
            "session":{"userid":client.login.user_id,"charid":client.session.int("charid").unwrap()},"coverage":step.coverage})
    }

    fn save(&self) {
        let data = json!({"schema":"abyssal-deadspace-minimal-production-capture-v1","fixture":"real-gameplay",
            "run_id":self.run,"scenario":self.scenario,"process":std::process::id(),
            "actual_argv":std::env::args().collect::<Vec<_>>(),"records":self.records});
        let file = std::fs::File::create(self.directory.join(format!("{}-capture.json",self.scenario))).unwrap();
        serde_json::to_writer_pretty(file, &data).unwrap();
    }

    pub async fn call(&mut self, client: &mut Client, step: Step, inputs: Json) {
        assert!(self.calls.insert(step.id.clone()), "unique call identity");
        assert!(step.id.bytes().all(|b|b.is_ascii_alphanumeric() || b==b'-'));
        let kwargs = Value::Dict(vec![]);
        let request = Value::tuple([Value::Tuple(step.args.clone()), kwargs.clone()]);
        let result_kind = if step.error { "error" } else { "response" };
        let session = json!({"userid":client.login.user_id,"charid":client.session.int("charid").unwrap()});
        let mut expected = vec![];
        for (kind,value) in [("request",&request),(result_kind,&step.expected)] {
            let mut record=self.metadata(&step,client,kind);
            record["value"]=project(value);
            expected.push(record);
        }
        let shard = json!({"schema":"abyssal-deadspace-minimal-expectations-v1","run_id":self.run,"scenario":self.scenario,
            "authority":"independent real startup SDE, fixture and persisted pre-call observations",
            "freeze":{"before_operations":true},"receipt":self.receipt,"inputs":inputs,"records":expected});
        let bytes=serde_json::to_vec_pretty(&shard).unwrap();
        let path=format!("{}-{}-expectations.json",self.scenario,step.id);
        let mut file=std::fs::OpenOptions::new().write(true).create_new(true).open(self.directory.join(&path)).unwrap();
        file.write_all(&bytes).unwrap();
        file.sync_all().unwrap();
        let digest=infinity_core::hash::sha256_hex(&bytes);
        eprintln!("ABYSSAL FREEZE scenario={} call={} bytes={} sha256={digest}",self.scenario,step.id,bytes.len());
        self.shards.push(json!({"path":path,"sha256":digest}));
        let mut record=self.metadata(&step,client,"request");
        record["marshal_hex"]=json!(hex(&marshal::dumps(&request)));
        record["receipt"]=self.receipt.clone();
        self.records.push(record);
        self.save();
        let result=crate::services::dispatch(client,&Call { request:None,service:step.service,method:step.method,
            args:&step.args,kwargs:&kwargs,bound:false,bind_params:None }).await;
        let (kind,value)=match result {
            Ok(value)=>("response",value),
            Err(CallError::User {msg,dict})=>("error",Value::tuple([Value::str(msg),Value::dict(dict)])),
            Err(error)=>panic!("unexpected internal root-dispatch failure: {error:?}"),
        };
        let mut record=self.metadata(&step,client,kind);
        record["session"]=session;
        record["marshal_hex"]=json!(hex(&marshal::dumps(&value)));
        record["receipt"]=self.receipt.clone();
        self.records.push(record);
        self.save();
        assert_eq!(kind,result_kind,"{}",step.id);
        assert_eq!(project(&value),project(&step.expected),"{}",step.id);
        if step.error { assert_eq!(value,step.expected,"raw error tuple and hashable Abyss error arguments"); }
        assert_eq!(marshal::loads(&marshal::dumps(&value)).unwrap(),value);
    }

    pub fn finish(self) {
        assert!(!self.shards.is_empty());
        assert_eq!(self.records.len(),self.calls.len()*2);
        let index=json!({"schema":"abyssal-deadspace-minimal-expectations-v1","scenario":self.scenario,
            "run_id":self.run,"authority":"index of immutable independent per-call pre-operation shards","shards":self.shards});
        let file=std::fs::OpenOptions::new().write(true).create_new(true)
            .open(self.directory.join(format!("{}-expectations.json",self.scenario))).unwrap();
        serde_json::to_writer_pretty(file,&index).unwrap();
        self.save();
    }
}

pub(super) fn receipt(name:&str)->Json {
    let value:Json=serde_json::from_str(&std::env::var(name).expect("Main supplies actual process provenance")).unwrap();
    for (field,length) in [("base_sha",40),("head_sha",40),("manifest_sha256",64)] {
        let digest=value["source"][field].as_str().unwrap();
        assert_eq!(digest.len(),length,"source {field}");
        assert!(digest.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b)));
    }
    assert!(value["source"]["dirty"].is_boolean());
    assert!(!value["source"]["wip_summary"].as_str().unwrap().is_empty());
    let command=value["source"]["producer_command"].as_str().unwrap();
    let argv=std::env::args().collect::<Vec<_>>();
    // Receipts are supplied by the runner, never fabricated by an orchestrator.
    // The original full command and observed argv are both retained as evidence.
    for arg in &argv {assert!(command.contains(arg),"producer_command omits actual argv element: {arg}");}
    assert!(argv.windows(2).any(|args|args[0]=="--exact"&&args[1].starts_with("services::abyssal::tests::")));
    assert!(!value["run"].as_str().unwrap().is_empty());
    let binary=value["binary"].as_str().unwrap();
    assert_eq!(binary.len(),64);
    assert!(binary.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b)));
    value
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b|format!("{b:02x}")).collect()
}
