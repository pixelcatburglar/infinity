//! Retained raw service-boundary evidence for the rapid-licence native consumer.
//! Uses the existing crate-choice marshal capture convention, not a simulated host.
//! Expectations and economic oracles are written before any operation; every call
//! saves a partial receipt before semantic assertions, including refusal evidence.
use super::*;
use serde_json::{json, Value as Json};
use std::{io::{Read, Write}, path::PathBuf};
use sha2::Digest;

pub(super) const AUTHORITY: &str = "startup published licence explicit targets and prerequisite closure; skill rank thresholds; pre-operation durable player state; per-item inventory and explicit-target overlap rules";
pub(super) fn hex(bytes: &[u8]) -> String { bytes.iter().map(|b| format!("{b:02x}")).collect() }
pub(super) fn project(value: &Value) -> Json {
    match value {
        Value::None => Json::Null,
        Value::Bool(v) => json!(v), Value::Int(v) => json!(v), Value::Float(v) => json!(v),
        Value::Tuple(v) | Value::List(v) => Json::Array(v.iter().map(project).collect()),
        Value::Dict(v) => Json::Object(v.iter().map(|(k,v)| (k.as_text().map(|s| s.into_owned()).unwrap_or_else(|| k.as_int().unwrap().to_string()), project(v))).collect()),
        Value::Bytes(v) => json!(String::from_utf8(v.clone()).unwrap()),
        Value::Unicode(v) => json!(v),
        Value::DbRow { descriptor, .. } => {
            let desc = marshal::DbRowDescriptor::from_value(descriptor).unwrap();
            let mut fields: serde_json::Map<_,_> = desc.columns.iter().map(|(name,_)| (name.clone(), project(&desc.get(value,name).unwrap()))).collect();
            let quantity=desc.get(value,"quantity").unwrap().as_int().unwrap();
            for (name,_) in &desc.virtual_columns {
                fields.insert(name.clone(), match name.as_str() {
                    "stacksize" => json!(quantity.max(1)),
                    "singleton" => json!(if quantity<0 {1}else{0}),
                    _ => panic!("unknown inventory virtual column"),
                });
            }
            Json::Object(fields)
        }
        Value::Reduce { data, .. } => {
            let parts = data.items().unwrap();
            let Value::Global(class) = &parts[0] else { panic!("native reduce callable") };
            if class.ends_with("CharacterSkillEntry") {
                let args = parts[1].items().unwrap();
                json!({"typeID":project(&args[0]),"trainedSkillLevel":project(&args[1]),"trainedSkillPoints":project(&args[2]),"skillRank":project(&args[3]),"virtualSkillLevel":project(&args[4])})
            } else { project(parts.last().unwrap()) }
        }
        Value::Instance(_, state) => project(state),
        other => panic!("unsupported native semantic projection: {other:?}"),
    }
}
pub(super) fn row(id: &str, kind: &str, method: &str, call: &str, character: i64, value: Json) -> Json {
    json!({"id":id,"kind":kind,"service":"skillHandler","method":method,"call_id":call,"recipients":[character],"value":value,"authority":AUTHORITY})
}
pub(super) struct Capture {
    directory: Option<PathBuf>, name: String, run: String, receipt: Json,
    frozen: Vec<u8>, expected: Vec<Json>, records: Vec<Json>, internal: Vec<Json>, observed: Json,
}
impl Capture {
    pub(super) fn freeze(name: &str, expected: Vec<Json>, oracle: Json, internal: Vec<Json>) -> Self {
        let directory = std::env::var_os("RAPID_LICENCES_CAPTURE_DIR").map(PathBuf::from);
        let run = std::env::var("RAPID_LICENCES_CAPTURE_RUN").unwrap_or_else(|_| format!("{}-{name}",std::process::id()));
        let receipt = if directory.is_some() {
            let source: Json = serde_json::from_str(&std::env::var("RAPID_LICENCES_CAPTURE_SOURCE").expect("Main supplies complete actual source receipt")).unwrap();
            let mut binary = std::fs::File::open(std::env::current_exe().unwrap()).unwrap();
            let mut hash = sha2::Sha256::new(); let mut buffer = [0; 16384];
            loop { let n=binary.read(&mut buffer).unwrap(); if n==0 {break} hash.update(&buffer[..n]); }
            let mut receipt=json!({"source":source,"binary":hex(&hash.finalize()),"run":run});
            if let Ok(parent)=std::env::var("RAPID_LICENCES_CAPTURE_PARENT") { receipt["parent"]=serde_json::from_str(&parent).unwrap(); }
            receipt
        } else { Json::Null };
        let frozen=serde_json::to_vec(&json!({"records":expected,"oracle":oracle,"internal_effects":internal})).unwrap();
        if let Some(dir)=&directory {
            let mut file=std::fs::OpenOptions::new().write(true).create_new(true).open(dir.join(format!("{name}.frozen.json"))).unwrap();
            file.write_all(&frozen).unwrap(); file.sync_all().unwrap();
        }
        Self { directory,name:name.into(),run,receipt,frozen,expected,records:vec![],internal:vec![],observed:json!({}) }
    }
    fn record(&mut self,id:&str,kind:&str,method:&str,call:&str,character:i64,value:&Value) {
        self.records.push(json!({"id":id,"kind":kind,"service":"skillHandler","method":method,"call_id":call,"recipients":[character],"marshal_hex":hex(&marshal::dumps(value)),"receipt":self.receipt}));
    }
    pub(super) fn save(&self) {
        if let Some(dir)=&self.directory {
            let production=json!({"schema":"skill-rapid-licences-production-capture-v1","fixture":"real-gameplay","run_id":self.run,"records":self.records,"internal_effects":self.internal,"observed_after":self.observed});
            let expectations=json!({"schema":"skill-rapid-licences-expectations-v1","run_id":self.run,"records":self.expected,"frozen_template_hex":hex(&self.frozen),"frozen_template_size":self.frozen.len(),"frozen_template_sha256":infinity_core::hash::sha256_hex(&self.frozen)});
            for (suffix,value) in [("capture",production),("expectations",expectations)] {
                let path=dir.join(format!("{}.{suffix}.json",self.name));
                let partial=path.with_extension("partial");
                let file=std::fs::File::create(&partial).unwrap();
                serde_json::to_writer_pretty(&file,&value).unwrap(); file.sync_all().unwrap();
                std::fs::rename(partial,path).unwrap();
            }
        }
    }
    pub(super) async fn call(&mut self, scene:&mut Scene, scenario:&str, id:&str,args:&[Value]) -> CallResult {
        let character=scene.character;
        self.record(&format!("{id}.request"),"request","HandleSkillRapidLicences",id,character,&Value::tuple([Value::Tuple(args.to_vec()),Value::Dict(vec![])]));
        self.save();
        let result=super::super::super::dispatch(&mut scene.client,&Call {request:None,service:"skillHandler",method:"HandleSkillRapidLicences",args,kwargs:&Value::Dict(vec![]),bound:true,bind_params:None}).await.unwrap();
        let (kind,value)=match &result { Ok(v)=>("response",v.clone()),Err(infinity_service::call::CallError::User{msg,dict})=>("error",Value::tuple([Value::str(msg),Value::Dict(dict.iter().map(|(k,v)|(Value::str(k),v.clone())).collect())])),Err(e)=>("error",Value::unicode(format!("{e:?}"))) };
        self.record(&format!("{id}.{kind}"),kind,"HandleSkillRapidLicences",id,character,&value);
        let mut notices=Vec::new();
        while let Ok((method,args))=scene.notices.try_recv() {
            let value=Value::Tuple(args);
            if method==crate::client::BRAIN_REFRESH {
                self.internal.push(json!({"id":format!("{id}.brain"),"method":method,"call_id":id,"recipients":[character],"value":project(&value),"authority":AUTHORITY,"receipt":self.receipt}));
            } else {
                self.record(&format!("{id}.{method}"),"notification",&method,id,character,&value);
                notices.push((method,value));
            }
        }
        self.save();
        self.observed[scenario]=scene.snapshot().await;
        self.save();
        self.assert_value(&format!("{id}.{kind}"),&value);
        for (method,value) in notices { self.assert_value(&format!("{id}.{method}"),&value); }
        result
    }
    fn assert_value(&self,id:&str,value:&Value) {
        let expected=self.expected.iter().find(|r|r["id"]==id).expect("unexpected real delivery");
        let mut semantic=project(value);
        if expected["method"]=="OnServerSkillsChanged" {
            let timestamp=value.items().unwrap()[2].as_int().unwrap();
            let range=&expected["timestamp_range"];
            assert!(range["min"].as_i64().unwrap()<=timestamp && timestamp<=range["max"].as_i64().unwrap());
            semantic.as_array_mut().unwrap().truncate(2);
        }
        assert_eq!(semantic,expected["value"],"native semantic projection {id}");
    }
    pub(super) fn finish(&self) {
        self.save();
        let frozen:Json=serde_json::from_slice(&self.frozen).unwrap();
        assert_eq!(self.observed,frozen["oracle"]["expected_after"]);
        assert_eq!(self.records.len(),self.expected.len(),"complete exact record set");
        let internal:Vec<_>=self.internal.iter().cloned().map(|mut v|{v.as_object_mut().unwrap().remove("receipt");v}).collect();
        assert_eq!(json!(internal),frozen["internal_effects"]);
    }
}
