//! Immutable pre-action expectations and raw real-dispatch marshal receipts.
//! Mirrors charMgr/notebook and character creation values, preserving Python
//! types and original KeyVal identity. Inputs are fixture-authored; no response
//! is used to create an expectation. Captures do not claim GUI delivery.
use crate::client::Client;
use infinity_service::call::{Call, CallError};
use marshal::Value;
use serde_json::{json, Value as Json};
use sha2::{Digest, Sha256};
use std::{io::{Read, Write}, path::PathBuf};
use infinity_core::hash::{hex_bytes, sha256_hex};

pub(super) fn typed(v: &Value) -> Json {
    match v {
        Value::None => json!({"type":"none"}),
        Value::Bool(x) => json!({"type":"bool","value":x}),
        Value::Int(x) => json!({"type":if i32::try_from(*x).is_ok(){"int"}else{"long"},"value":x}),
        Value::Float(x) => json!({"type":"float","value":x}),
        Value::Bytes(x) => json!({"type":"str","value":std::str::from_utf8(x).unwrap()}),
        Value::SharedBytes(x) => json!({"type":"str","value":std::str::from_utf8(x).unwrap()}),
        Value::Unicode(x) => json!({"type":"unicode","value":x}),
        Value::Tuple(x) | Value::List(x) => json!({"type":if matches!(v,Value::Tuple(_)){"tuple"}else{"list"},"items":x.iter().map(typed).collect::<Vec<_>>()}),
        Value::Dict(x) => json!({"type":"dict","items":x.iter().map(|(k,v)|json!([typed(k),typed(v)])).collect::<Vec<_>>()}),
        Value::Instance(class, state) => {
            let class=class.as_text().expect("instance class retains its original identity");
            let Value::Dict(fields) = &**state else { panic!("instance state must remain a dictionary") };
            if class == "carbon.common.script.sys.row.Row" {
                let header=state.get("header").unwrap().items().unwrap();
                let line=state.get("line").unwrap().items().unwrap();
                return json!({"type":"row","class":class,"fields":header.iter().zip(line).map(|(k,v)|json!([k.as_text().unwrap(),typed(v)])).collect::<Vec<_>>()});
            }
            assert_eq!(class,"utillib.KeyVal","unsupported original instance identity");
            json!({"type":"keyval","class":class,"fields":fields.iter().map(|(k,v)|json!([k.as_text().unwrap(),typed(v)])).collect::<Vec<_>>()})
        }
        other => panic!("unsupported profile capture value {other:?}"),
    }
}
pub(super) fn session(c: &Client) -> Json {
    let mut fields = serde_json::Map::new();
    for key in ["userid","charid","corpid","role","genderID","raceID","bloodlineID","stationid","solarsystemid","solarsystemid2","allianceid"] {
        fields.insert(key.into(),json!(c.session.int(key)));
    }
    fields.insert("sid".into(),json!(c.session.sid));
    fields.insert("login_userid".into(),json!(c.login.user_id));
    fields.insert("login_role".into(),json!(c.login.role));
    Json::Object(fields)
}
#[derive(Clone)]
pub(super) struct Step {
    pub id: &'static str, pub service: &'static str, pub method: &'static str,
    pub args: Vec<Value>, pub expected: Value, pub error: Json,
    pub before: Json, pub after: Json, pub notifications: Vec<Json>,
}
impl Step {
    pub(super) fn ok(c: &Client, id: &'static str, service: &'static str, method: &'static str, args: Vec<Value>, expected: Value) -> Self {
        Self { id,service,method,args,expected,error:Json::Null,before:session(c),after:session(c),notifications:vec![] }
    }
    pub(super) fn refuse(c: &Client, id: &'static str, service: &'static str, method: &'static str, args: Vec<Value>, error: CallError) -> Self {
        let mut step=Self::ok(c,id,service,method,args,Value::None);
        step.error=error_json(&error); step
    }
    fn expectation(&self) -> Json {
        json!({"id":self.id,"service":self.service,"method":self.method,"args":typed(&Value::Tuple(self.args.clone())),"kwargs":typed(&Value::Dict(vec![])),"expected":typed(&self.expected),"error":self.error,"session":self.before,"session_before":self.before,"session_after":self.after,"notifications":self.notifications})
    }
}
fn error_json(error: &CallError) -> Json {
    match error {
        CallError::User {msg,dict} => json!({"kind":"UserError","message":msg,"params":typed(&Value::Dict(dict.iter().map(|(k,v)|(Value::str(k),v.clone())).collect()))}),
        other => panic!("unexpected internal dispatch error {other:?}"),
    }
}
pub(super) struct Recipient {
    pub character:i64, pub session:Json,
    pub rx:tokio::sync::mpsc::UnboundedReceiver<(String,Vec<Value>)>,
}
impl Recipient {
    pub(super) fn register(c:&Client, character:i64, session:Json)->Self {
        let (tx,rx)=tokio::sync::mpsc::unbounded_channel();
        c.world.register_pilot(character,tx);
        Self {character,session,rx}
    }
}
pub(super) fn notification(character:i64, receiver:Json, event:&str, args:Vec<Value>)->Json {
    json!({"recipient":character,"receiver_session":receiver,"event":event,"args":typed(&Value::Tuple(args)),"destination":{"kind":"pilot","character_id":character},"evidence":"hub-channel"})
}
pub(super) struct Capture {
    directory: Option<PathBuf>, scenario: &'static str, run_id: String,
    receipt: Json, hash: String, records: Vec<Json>, expected: Vec<Json>,
}
impl Capture {
    pub(super) fn freeze(scenario: &'static str, exact: &'static str, steps: &[Step]) -> Self {
        let directory=std::env::var_os("CHARACTER_PROFILE_AND_RECUSTOMIZATION_CAPTURE_DIR").map(PathBuf::from);
        let run_id=if directory.is_some() {std::env::var("CHARACTER_PROFILE_AND_RECUSTOMIZATION_RUN_ID").expect("actual run identity required")} else {format!("{scenario}-{}",std::process::id())};
        let argv:Vec<_>=std::env::args().collect();
        let receipt=if directory.is_some() {
            let source:Json=serde_json::from_str(&std::env::var("CHARACTER_PROFILE_AND_RECUSTOMIZATION_SOURCE_BINDING").expect("source binding required")).unwrap();
            for key in ["base_sha","head_sha","dirty_diff_sha256","producer_command","binary_path","wip_summary"] {
                assert!(!source[key].as_str().expect("source binding field required").is_empty());
            }
            assert_eq!(source["binary_path"],json!(std::env::current_exe().unwrap().to_string_lossy()));
            assert_eq!(source["producer_argv"],json!(argv));
            assert_eq!(source["run_id"],run_id);
            let mut file=std::fs::File::open(std::env::current_exe().unwrap()).unwrap();
            let mut hash=Sha256::new(); let mut buffer=[0;16384];
            loop { let n=file.read(&mut buffer).unwrap(); if n==0 {break;} hash.update(&buffer[..n]); }
            json!({"source":source,"binary":hex_bytes(&hash.finalize()),"argv":argv,"run_id":run_id})
        } else {Json::Null};
        let expected:Vec<_>=steps.iter().map(Step::expectation).collect();
        let bytes=serde_json::to_vec_pretty(&json!({"schema":"character-profile-and-recustomization-expectations-v1","scenario":scenario,"run_id":run_id,"exact":exact,"records":expected,"client":{}})).unwrap();
        let hash=sha256_hex(&bytes);
        if let Some(dir)=&directory {
            let mut file=std::fs::OpenOptions::new().write(true).create_new(true).open(dir.join(format!("{scenario}.expectations.json"))).unwrap();
            file.write_all(&bytes).unwrap(); file.sync_all().unwrap();
        }
        Self {directory,scenario,run_id,receipt,hash,records:vec![],expected}
    }
    pub(super) async fn call(&mut self,c:&mut Client,step:&Step)->Value {
        assert_eq!(self.expected[self.records.len()],step.expectation());
        assert_eq!(session(c),step.before,"{} before session",step.id);
        let kwargs=Value::Dict(vec![]);
        let request=marshal::dumps(&Value::tuple([Value::Tuple(step.args.clone()),kwargs.clone()]));
        let before=marshal::dumps(&Value::Dict(c.session.attributes().map(|(key,value)|(Value::str(key),value.clone())).collect()));
        let result=crate::services::dispatch(c,&Call {request:None,service:step.service,method:step.method,args:&step.args,kwargs:&kwargs,bound:false,bind_params:None}).await;
        let (reply,error)=match result {
            Ok(value)=>(value,Json::Null),
            Err(error)=>{let projected=error_json(&error); let CallError::User{msg,dict}=error else {unreachable!()}; (infinity_service::values::user_error(&msg,dict),projected)}
        };
        let bytes=marshal::dumps(&reply);
        self.records.push(json!({"id":step.id,"service":step.service,"method":step.method,"args":typed(&Value::Tuple(step.args.clone())),"kwargs":typed(&kwargs),"session":step.before,"session_before":step.before,"session_after":session(c),"error":error,"notifications":[],"receipt":self.receipt,"request_hex":hex_bytes(&request),"request_size":request.len(),"request_sha256":sha256_hex(&request),"marshal_hex":hex_bytes(&bytes),"marshal_size":bytes.len(),"marshal_sha256":sha256_hex(&bytes)}));
        let queued:Vec<_>=c.outbox.drain(..).map(|packet| {
            let bytes=marshal::dumps(&packet.to_value());
            json!({"command":packet.command,"packet_hex":hex_bytes(&bytes),"packet_size":bytes.len(),"packet_sha256":sha256_hex(&bytes)})
        }).collect();
        self.records.last_mut().unwrap()["queued_packets"]=json!(queued);
        let after=marshal::dumps(&Value::Dict(c.session.attributes().map(|(key,value)|(Value::str(key),value.clone())).collect()));
        let record=self.records.last_mut().unwrap();
        record["session_before_hex"]=json!(hex_bytes(&before)); record["session_before_size"]=json!(before.len()); record["session_before_sha256"]=json!(sha256_hex(&before));
        record["session_after_hex"]=json!(hex_bytes(&after)); record["session_after_size"]=json!(after.len()); record["session_after_sha256"]=json!(sha256_hex(&after));
        self.save();
        assert_eq!(error,step.error,"{} error",step.id);
        if error.is_null() {assert_eq!(typed(&reply),typed(&step.expected),"{} reply",step.id);}
        assert_eq!(session(c),step.after,"{} after session",step.id);
        reply
    }
    pub(super) fn channels(&mut self,step:&Step,recipients:&mut [Recipient]) {
        let mut actual=vec![];
        for recipient in recipients {
            while let Ok((event,args))=recipient.rx.try_recv() {
                let mut entry=notification(recipient.character,recipient.session.clone(),&event,args.clone());
                let bytes=marshal::dumps(&Value::tuple([Value::Int(1),Value::Tuple(args)]));
                entry["marshal_hex"]=json!(hex_bytes(&bytes));
                entry["marshal_size"]=json!(bytes.len());
                entry["marshal_sha256"]=json!(sha256_hex(&bytes));
                actual.push(entry);
            }
        }
        let metadata:Vec<_>=actual.iter().map(|entry| {
            let mut entry=entry.clone();
            for key in ["marshal_hex","marshal_size","marshal_sha256"] {entry.as_object_mut().unwrap().remove(key);}
            entry
        }).collect();
        assert_eq!(metadata,step.notifications,"{} genuine channel notifications",step.id);
        self.records.last_mut().unwrap()["notifications"]=json!(actual);
        self.save();
    }
    fn save(&self) {
        let Some(dir)=&self.directory else {return};
        let path=dir.join(format!("{}.capture.json",self.scenario));
        let partial=path.with_extension("partial");
        let file=std::fs::File::create(&partial).unwrap();
        serde_json::to_writer_pretty(&file,&json!({"schema":"character-profile-and-recustomization-production-capture-v1","fixture":"real-gameplay","scenario":self.scenario,"run_id":self.run_id,"expectations_sha256":self.hash,"first_action":{"sequence":1,"expectations_sha256":self.hash},"records":self.records})).unwrap();
        file.sync_all().unwrap(); std::fs::rename(partial,path).unwrap();
    }
    pub(super) fn finish(self) {
        assert_eq!(self.records.len(),self.expected.len());
        for (actual,expected) in self.records.iter().zip(&self.expected) {
            assert_eq!(actual["notifications"].as_array().unwrap().len(),expected["notifications"].as_array().unwrap().len());
        }
        self.save();
    }
}
