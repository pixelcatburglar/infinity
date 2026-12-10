//! Retained real root-dispatch values and native World sender payloads.
//! One authored pre-action plan drives assertions and native capture alike.
//! Only source/executable receipts come from the runner; never expected replies.
use super::*;
use infinity_core::hash::sha256_hex;
use std::{io::{Read,Write},path::PathBuf};
use sha2::Digest;

fn hex(bytes:&[u8])->String { bytes.iter().map(|b|format!("{b:02x}")).collect() }
fn bytes(record:&mut Json,prefix:&str,raw:&[u8]) {
    record[format!("{prefix}_hex")]=json!(hex(raw));
    record[format!("{prefix}_size")]=json!(raw.len());
    record[format!("{prefix}_sha256")]=json!(sha256_hex(raw));
}
pub(super) fn primitive(value:&Value)->Json {
    match value {
        Value::None=>Json::Null,Value::Bool(v)=>json!(v),Value::Int(v)=>json!(v),Value::Float(v)=>json!(v),
        Value::Tuple(v)|Value::List(v)=>Json::Array(v.iter().map(primitive).collect()),
        Value::Dict(v)=>Json::Object(v.iter().map(|(k,v)|(k.as_text().unwrap().into_owned(),primitive(v))).collect()),
        value=>value.as_text().map(|s|json!(s)).unwrap_or(Json::Null),
    }
}
pub(super) struct Capture {
    directory:Option<PathBuf>,scenario:&'static str,run_id:String,receipt:Json,
    digest:String,expectations:Json,returns:std::collections::BTreeMap<String,Value>,
    sequence:usize,records:Vec<Json>,auxiliary_notifications:Vec<Json>,
}
impl Capture {
    pub fn freeze(scenario:&'static str,plan:plans::Plan)->Self {
        let directory=std::env::var_os("SPACE_AGENT_WARP_CAPTURE_DIR").map(PathBuf::from);
        let mut receipt=Json::Null;
        let mut run_id=format!("{scenario}-{}",std::process::id());
        if directory.is_some() {
            let source:Json=serde_json::from_slice(&std::fs::read(std::env::var_os("SPACE_AGENT_WARP_SOURCE_RECEIPT").expect("source receipt required")).unwrap()).unwrap();
            run_id=source["run_id"].as_str().unwrap().to_owned(); assert!(!run_id.is_empty());
            for (key,len) in [("base_sha",40),("head_sha",40),("dirty_diff_sha256",64)] {
                let value=source[key].as_str().unwrap();assert_eq!(value.len(),len);
                assert!(value.bytes().all(|b|b.is_ascii_hexdigit()&&!b.is_ascii_uppercase()));
            }
            for key in ["wip_summary","producer_command"] { assert!(source[key].is_string()); }
            let argv:Vec<_>=std::env::args().collect();assert_eq!(source["producer_argv"],json!(argv));
            let exe=std::env::current_exe().unwrap();
            assert_eq!(PathBuf::from(source["binary_path"].as_str().unwrap()).canonicalize().unwrap(),exe.canonicalize().unwrap());
            let mut file=std::fs::File::open(exe).unwrap();let mut hash=sha2::Sha256::new();let mut buffer=[0;16384];
            loop { let n=file.read(&mut buffer).unwrap();if n==0 {break;}hash.update(&buffer[..n]); }
            receipt=json!({"source":source,"argv":argv,"binary":hex(&hash.finalize()),"run_id":run_id});
        }
        let mut expectations=plan.document;
        expectations["schema"]=json!("space-agent-warp-expectations-v1");
        expectations["scenario"]=json!(scenario);expectations["run_id"]=json!(run_id);
        expectations["exact"]=json!(format!("{PREFIX}::{scenario}"));
        expectations["features"]=json!("tests-content,tests-ships");
        let raw=serde_json::to_vec_pretty(&expectations).unwrap();let digest=sha256_hex(&raw);
        if let Some(dir)=&directory {
            for (suffix,data) in [("expectations.json",raw.as_slice()),("freeze.sha256",digest.as_bytes())] {
                let mut file=std::fs::OpenOptions::new().write(true).create_new(true).open(dir.join(format!("{scenario}.{suffix}"))).unwrap();
                file.write_all(data).unwrap();file.sync_all().unwrap();
            }
        }
        Self {directory,scenario,run_id,receipt,digest,expectations,returns:plan.returns,
            sequence:0,records:vec![],auxiliary_notifications:vec![]}
    }
    fn push(&mut self,mut record:Json) {
        self.sequence+=1;record["sequence"]=json!(self.sequence);record["expectations_sha256"]=json!(self.digest);
        self.records.push(record);self.save();
    }
    pub async fn rpc(&mut self,client:&mut Client,id:&str,method:&str,bound:Option<i64>,args:Vec<Value>)->CallResult {
        self.preflight(id,method,bound,&args);
        let result=rig::dispatch(client,method,bound,&args).await;
        self.rpc_result(id,method,bound,&args,&result,client.login.user_id);result
    }
    pub fn preflight(&self,id:&str,method:&str,bound:Option<i64>,args:&[Value]) {
        let target=self.expectations["records"].as_array().unwrap().iter().find(|r|r["id"]==id&&r["kind"]=="rpc").expect("unplanned RPC");
        assert_eq!(target["method"],method);assert_eq!(target["bound_agent"],json!(bound));
        assert_eq!(target["args"],primitive(&Value::Tuple(args.to_vec())));
    }
    pub fn rpc_result(&mut self,id:&str,method:&str,bound:Option<i64>,args:&[Value],result:&CallResult,account:i64) {
        self.preflight(id,method,bound,args);
        let target=self.expectations["records"].as_array().unwrap().iter().find(|r|r["id"]==id).unwrap();
        let mut record=json!({"id":id,"kind":"rpc","evidence":"root-dispatch","stream":account.to_string(),
            "service":"agentMgr","method":method,"call_id":self.sequence+1,"args":primitive(&Value::Tuple(args.to_vec())),
            "kwargs":{},"bound_agent":bound});
        bytes(&mut record,"request",&marshal::dumps(&Value::tuple([Value::Tuple(args.to_vec()),Value::Dict(vec![])])));
        let value=match result {
            Ok(value)=>{
                assert_eq!(target["outcome"],"return","{id}");
                if let Some(expected)=self.returns.get(id) {assert_eq!(value,expected,"pre-action expectation: {id}");}
                record["outcome"]=json!("return");value.clone()
            },
            Err(CallError::User {msg,dict})=>{
                assert_eq!(target["outcome"],"user_error","{id}");
                assert_eq!(msg,target["error"]["message"].as_str().unwrap(),"{id}");
                let text=target["error"]["params"]["fields"]["notify"]["value"].as_str().unwrap();
                assert_eq!(dict,&vec![("notify".into(),Value::unicode(text))],"{id}");
                record["outcome"]=json!("user_error");record["error"]=json!(msg);
                infinity_service::values::user_error(msg,dict.clone())
            },
            Err(error)=>panic!("unexpected internal failure {error:?}"),
        };
        bytes(&mut record,"marshal",&marshal::dumps(&value));self.push(record);
    }
    pub fn state(&mut self,id:&str,observed:Json) {
        assert!(self.expectations["records"].as_array().unwrap().iter().any(|r|r["id"]==id&&r["kind"]=="state"),"unplanned state");
        self.push(json!({"id":id,"kind":"state","stream":"world","observed":observed}));
    }
    pub fn client_notifications(&mut self,client:&mut Client) {
        for packet in client.outbox.drain(..) {
            let infinity_wire::macho::Address::Broadcast {broadcast_id,..}=&packet.destination else{continue;};
            let name=broadcast_id.as_text().unwrap();
            let Some(envelope)=packet.body.first().and_then(Value::items) else{continue;};
            let Some(raw)=envelope.get(1).and_then(Value::as_bytes) else{continue;};
            self.notice(&name,raw);
            let record=self.auxiliary_notifications.last_mut().unwrap();
            record["evidence"]=json!("root-dispatch");record["stream"]=json!(client.login.user_id.to_string());
        }
        self.save();
    }
    pub fn notice(&mut self,name:&str,raw:&[u8]) {
        let mut frames=vec![];
        if name=="DoDestinyUpdate" {
            // Keep actual byte-string leaves from the sender's native payload,
            // including the binary SetState/AddBalls frame, without rebuilding it.
            fn leaves(value:&Value,frames:&mut Vec<Json>) {
                match value {
                    Value::Tuple(items)|Value::List(items)=>for item in items {leaves(item,frames);},
                    Value::Dict(items)=>for (_,item) in items {leaves(item,frames);},
                    value=>if let Some(raw)=value.as_bytes() {
                        let mut blob=json!({});bytes(&mut blob,"frame",raw);frames.push(blob);
                    },
                }
            }
            leaves(&marshal::loads(raw).unwrap(),&mut frames);
        }
        self.sequence+=1;
        let mut record=json!({"id":format!("notice-{}",self.auxiliary_notifications.len()+1),"kind":"notification",
            "evidence":"world-sender","stream":"pilot","name":name,"frames":frames,
            "sequence":self.sequence,"expectations_sha256":self.digest});
        bytes(&mut record,"marshal",raw);self.auxiliary_notifications.push(record);self.save();
    }
    fn save(&self) {
        let Some(dir)=&self.directory else{return;};
        let document=json!({"schema":"space-agent-warp-production-capture-v1","scenario":self.scenario,"run_id":self.run_id,
            "receipt":self.receipt,"expectations_sha256":self.digest,"first_action":{"sequence":1,"expectations_sha256":self.digest},
            "records":self.records,"auxiliary_notifications":self.auxiliary_notifications});
        let path=dir.join(format!("{}.capture.json",self.scenario));let partial=path.with_extension("partial");
        let file=std::fs::File::create(&partial).unwrap();serde_json::to_writer_pretty(&file,&document).unwrap();file.sync_all().unwrap();std::fs::rename(partial,path).unwrap();
    }
    pub fn finish(self) {
        let targets=self.expectations["records"].as_array().unwrap();
        assert_eq!(targets.len(),self.records.len(),"missing frozen evidence");
        for target in targets {assert!(self.records.iter().any(|r|r["id"]==target["id"]&&r["kind"]==target["kind"]),"missing target {}",target["id"]);}
        self.save();
    }
}
