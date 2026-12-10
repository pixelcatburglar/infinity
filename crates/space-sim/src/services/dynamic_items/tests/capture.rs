//! Pre-action contracts and lossless dispatch captures for dynamic-item clients.
//! Mirrors the dynamicItemService and repairableShipMgr call boundaries; game
//! snapshots remain observations, never expected values. No socket/session/GUI
//! delivery is inferred from a decoded marshal frame.
use crate::client::Client;
use infinity_service::call::{Call, CallError};
use infinity_core::hash::{hex_bytes, sha256_hex};
use marshal::Value;
use serde_json::{json, Value as Json};
use sha2::{Digest, Sha256};
use std::{io::{Read, Write}, path::PathBuf};

// Symbolic identities exist only in frozen plans; real requests always contain
// the actual allocated IDs. No outcome, quantity or random draw can be bound.
pub(super) const CREATED: i64 = -1_000_000_000_001;
pub(super) const WITHDRAWN: i64 = -1_000_000_000_002;
pub(super) const REMUTATED: i64 = -1_000_000_000_003;
pub(super) const GROUP: i64 = -1_000_000_000_004;
pub(super) const MEMBER: i64 = -1_000_000_000_005;
pub(super) const MUTATOR_BOUND: i64 = -1_000_000_000_006;
pub(super) const INPUT_BOUND: i64 = -1_000_000_000_007;
/// `game.items_item_id_seq` starts the player inventory identity band.
pub(super) const ITEM_FIRST: i64 = 1_000_000_000_000;
fn symbol(id: i64) -> Option<&'static str> {
    match id { CREATED => Some("created"), WITHDRAWN => Some("withdrawn"), REMUTATED => Some("remutated"), GROUP => Some("group"), MEMBER => Some("member"), MUTATOR_BOUND => Some("mutator_bound"), INPUT_BOUND => Some("input_bound"), _ => None }
}
pub(super) fn typed(v: &Value) -> Json {
    match v {
        Value::None => json!({"type":"none"}),
        Value::Bool(x) => json!({"type":"bool","value":x}),
        Value::Int(x) if symbol(*x).is_some() => json!({"type":"binding","name":symbol(*x).unwrap()}),
        Value::Int(x) => json!({"type":if i32::try_from(*x).is_ok(){"int"}else{"long"},"value":x}),
        Value::Float(x) => json!({"type":"float","value":x}),
        Value::Bytes(_) | Value::SharedBytes(_) => json!({"type":"str","value":v.as_text().unwrap()}),
        Value::Unicode(x) => json!({"type":"unicode","value":x}),
        Value::Tuple(x) | Value::List(x) => json!({"type":if matches!(v,Value::Tuple(_)){"tuple"}else{"list"},"items":x.iter().map(typed).collect::<Vec<_>>()}),
        Value::Dict(x) => json!({"type":"dict","items":x.iter().map(|(k,v)|json!([typed(k),typed(v)])).collect::<Vec<_>>()}),
        Value::DbRow {descriptor,..} => {
            let descriptor=marshal::DbRowDescriptor::from_value(descriptor).unwrap();
            let mut fields:Vec<_>=descriptor.columns.iter().map(|(name,_)|json!([name,typed(&descriptor.get(v,name).unwrap())])).collect();
            let quantity=descriptor.get(v,"quantity").unwrap().as_int().unwrap();
            let location=descriptor.get(v,"locationID").unwrap().as_int().unwrap();
            for (name,function) in &descriptor.virtual_columns {
                let value=match function.as_str() {
                    "eve.common.script.sys.eveCfg.StackSize"=>if quantity<0 {1}else{quantity},
                    "eve.common.script.sys.eveCfg.Singleton"=>if quantity<0 {-quantity}else{i64::from((30_000_000..40_000_000).contains(&location))},
                    other=>panic!("unsupported authored inventory virtual {other}"),
                };
                fields.push(json!([name,typed(&Value::Int(value))]));
            }
            json!({"type":"dbrow","class":"blue.DBRow","columns":descriptor.columns.iter().map(|(name,ty)|json!([name,*ty as i32])).collect::<Vec<_>>(),
                "virtual_columns":descriptor.virtual_columns,"fields":fields})
        }
        Value::Instance(class, state) => {
            let class = class.as_text().unwrap();
            if class == "carbon.common.script.sys.row.Row" {
                let header = state.get("header").unwrap().items().unwrap();
                let line = state.get("line").unwrap().items().unwrap();
                json!({"type":"row","class":class,"fields":header.iter().zip(line).map(|(k,v)|json!([k.as_text().unwrap(),typed(v)])).collect::<Vec<_>>()})
            } else {
                assert_eq!(class,"utillib.KeyVal");
                let Value::Dict(fields) = &**state else {panic!("KeyVal state")};
                json!({"type":"keyval","class":class,"fields":fields.iter().map(|(k,v)|json!([k.as_text().unwrap(),typed(v)])).collect::<Vec<_>>()})
            }
        }
        other => panic!("unsupported dynamic-item capture value {other:?}"),
    }
}
pub(super) fn session(c: &Client) -> Json {
    let mut result = serde_json::Map::new();
    for key in ["userid","charid","shipid","stationid","solarsystemid","solarsystemid2","corpid","role"] {
        result.insert(key.into(), json!(c.session.int(key)));
    }
    result.insert("sid".into(), json!(c.session.sid));
    result.insert("login_userid".into(), json!(c.login.user_id));
    result.insert("login_role".into(), json!(c.login.role));
    Json::Object(result)
}
pub(super) fn error(error: CallError) -> Json {
    match error {
        CallError::User { msg, dict } => json!({"kind":"UserError","message":msg,"params":typed(&Value::Dict(dict.into_iter().map(|(k,v)|(Value::str(k),v)).collect()))}),
        other => panic!("unexpected internal error {other:?}"),
    }
}
pub(super) fn node_range(lo: f64, hi: f64) -> Json { json!({"type":"float","min":lo,"max":hi}) }
pub(super) fn tuple(items: Vec<Json>) -> Json { json!({"type":"tuple","items":items}) }
pub(super) fn notice(c: &Client, event: &str, args: Json, pilot: bool) -> Json {
    json!({"event":event,"recipient":c.session.int("charid").unwrap(),"receiver_session":session(c),
        "destination":if pilot {json!({"kind":"pilot","character_id":c.session.int("charid").unwrap()})} else {json!({"kind":"broadcast","broadcast_id":event,"narrowcast":[],"idtype":"clientID"})},
        "evidence":if pilot {"hub-channel"} else {"production-packet"},"args":args})
}
pub(super) fn step(c: &Client, id: &str, service: &str, method: &str, args: Vec<Value>, expected: Json, refusal: Json, notifications: Vec<Json>) -> Json {
    json!({"id":id,"service":service,"method":method,"args":typed(&Value::Tuple(args)),"kwargs":typed(&Value::Dict(vec![])),
        "session_before":session(c),"session_after":session(c),"expected":expected,"error":refusal,"notifications":notifications})
}
pub(super) fn binding(record: &str) -> Json {
    json!({"record_id":record,"type":"long","min":ITEM_FIRST,"max":i64::MAX})
}
pub(super) fn state_binding(state: &str, field: &str, lo: i64, hi: i64) -> Json {
    json!({"state_id":state,"path":[field],"type":"long","min":lo,"max":hi})
}
pub(super) struct Capture {
    directory: Option<PathBuf>, scenario: &'static str, run: String, receipt: Json,
    digest: String, plan: Vec<Json>, records: Vec<Json>, states: Vec<Json>, actions: Vec<Json>, bindings: serde_json::Map<String,Json>,
}
impl Capture {
    pub(super) fn freeze(scenario: &'static str, exact: &str, plan: Vec<Json>, states: Vec<Json>, checks: Vec<Json>, bindings: Json, actions: Vec<Json>, fusion_rules: Json) -> Self {
        let directory = std::env::var_os("DYNAMIC_ITEM_LIFECYCLE_CAPTURE_DIR").map(PathBuf::from);
        let run = if directory.is_some() { std::env::var("DYNAMIC_ITEM_LIFECYCLE_RUN_ID").expect("independent run id") } else {format!("{scenario}-{}",std::process::id())};
        let argv: Vec<_> = std::env::args().collect();
        let receipt = if directory.is_some() {
            assert!(argv.iter().any(|s|s == "--exact") && argv.iter().any(|s|s == exact), "capture each lifecycle in its own exact process");
            let source: Json = serde_json::from_str(&std::env::var("DYNAMIC_ITEM_LIFECYCLE_SOURCE_BINDING").expect("source receipt")).unwrap();
            for key in ["base_sha","head_sha","dirty_diff_sha256","producer_command","binary_path","wip_summary"] { assert!(!source[key].as_str().unwrap().is_empty()); }
            let exe = std::env::current_exe().unwrap();
            assert_eq!(source["binary_path"],json!(exe.to_string_lossy()));
            assert_eq!(source["producer_argv"],json!(argv));
            assert_eq!(source["run_id"],run);
            let mut file = std::fs::File::open(exe).unwrap();
            let mut hash = Sha256::new(); let mut buffer = [0;16384];
            loop {let n=file.read(&mut buffer).unwrap();if n==0 {break;}hash.update(&buffer[..n]);}
            json!({"source":source,"binary":hex_bytes(&hash.finalize()),"argv":argv,"run_id":run,"process_id":std::process::id()})
        } else {Json::Null};
        let bytes = serde_json::to_vec_pretty(&json!({"schema":"dynamic-item-lifecycle-expectations-v1","scenario":scenario,"run_id":run,"exact":exact,
            "records":plan,"states":states,"checks":checks,"bindings":bindings,"actions":actions,"fusion_rules":fusion_rules})).unwrap();
        let digest = sha256_hex(&bytes);
        if let Some(dir) = &directory {
            let mut file = std::fs::OpenOptions::new().write(true).create_new(true).open(dir.join(format!("{scenario}.expectations.json"))).unwrap();
            file.write_all(&bytes).unwrap();file.sync_all().unwrap();
        }
        Self {directory,scenario,run,receipt,digest,plan,records:vec![],states:vec![],actions:vec![],bindings:serde_json::Map::new()}
    }
    pub(super) fn bind(&mut self, name: &str, id: i64) { assert!(self.bindings.insert(name.into(),json!(id)).is_none()); }
    pub(super) fn state(&mut self, id: &str, observed: Json) { self.states.push(json!({"id":id,"observed":observed}));self.save(); }
    pub(super) fn action(&mut self, id: &str, before: Json, c: &mut Client, rx: &mut tokio::sync::mpsc::UnboundedReceiver<(String,Vec<Value>)>) {
        let notifications = notifications(c,rx);
        self.actions.push(json!({"id":id,"session_before":before,"session_after":session(c),"notifications":notifications}));self.save();
    }
    pub(super) async fn call(&mut self, c: &mut Client, rx: &mut tokio::sync::mpsc::UnboundedReceiver<(String,Vec<Value>)>, id: &str, service: &str, method: &str, args: Vec<Value>) -> Value {
        self.request(c,rx,id,service,method,args,Value::Dict(vec![]),None).await
    }
    pub(super) async fn request(&mut self, c: &mut Client, rx: &mut tokio::sync::mpsc::UnboundedReceiver<(String,Vec<Value>)>, id: &str, service: &str, method: &str, args: Vec<Value>, kwargs: Value, bind: Option<Value>) -> Value {
        let expected = &self.plan[self.records.len()];
        assert_eq!(expected["id"],id);assert_eq!(expected["service"],service);assert_eq!(expected["method"],method);
        let before = session(c);
        let raw_before = marshal::dumps(&Value::Dict(c.session.attributes().map(|(k,v)|(Value::str(k),v.clone())).collect()));
        let request = marshal::dumps(&Value::tuple([Value::Tuple(args.clone()),kwargs.clone()]));
        let (sender,mut direct)=tokio::sync::mpsc::unbounded_channel();
        let previous=std::mem::replace(&mut c.notify_tx,sender);
        let result = crate::services::dispatch(c,&Call {request:None,service,method,args:&args,kwargs:&kwargs,bound:bind.is_some(),bind_params:bind.as_ref()}).await;
        c.notify_tx=previous;
        while let Ok((event,args))=direct.try_recv() {c.notify(&event,args);}
        let (reply,refusal) = match result {
            Ok(value)=>(value,Json::Null),
            Err(e)=>{
                let projected = match &e {
                    CallError::User {msg,dict} => json!({"kind":"UserError","message":msg,"params":typed(&Value::Dict(dict.iter().map(|(k,v)|(Value::str(k),v.clone())).collect()))}),
                    other => panic!("unexpected internal dispatch error {other:?}"),
                };
                let CallError::User {msg,dict}=e else {unreachable!()};
                (infinity_service::values::user_error(&msg,dict),projected)
            }
        };
        let bytes = marshal::dumps(&reply);
        let raw_after = marshal::dumps(&Value::Dict(c.session.attributes().map(|(k,v)|(Value::str(k),v.clone())).collect()));
        let observed = notifications(c,rx);
        self.records.push(json!({"id":id,"service":service,"method":method,"args":typed(&Value::Tuple(args)),"kwargs":typed(&kwargs),"error":refusal,"bound":bind.is_some(),"bind_params":bind.as_ref().map(typed),
            "session_before":before,"session_after":session(c),"request_hex":hex_bytes(&request),"request_size":request.len(),"request_sha256":sha256_hex(&request),
            "marshal_hex":hex_bytes(&bytes),"marshal_size":bytes.len(),"marshal_sha256":sha256_hex(&bytes),"notifications":observed,
            "session_before_hex":hex_bytes(&raw_before),"session_before_size":raw_before.len(),"session_before_sha256":sha256_hex(&raw_before),
            "session_after_hex":hex_bytes(&raw_after),"session_after_size":raw_after.len(),"session_after_sha256":sha256_hex(&raw_after)}));
        self.save();
        assert_eq!(self.records.last().unwrap()["error"],expected["error"],"{id} refusal");
        reply
    }
    fn save(&self) {
        let Some(dir)=&self.directory else {return};
        let path=dir.join(format!("{}.capture.json",self.scenario));let partial=path.with_extension("partial");
        let file=std::fs::File::create(&partial).unwrap();
        serde_json::to_writer_pretty(&file,&json!({"schema":"dynamic-item-lifecycle-production-capture-v1","fixture":"real-gameplay","scenario":self.scenario,"run_id":self.run,
            "expectations_sha256":self.digest,"first_action":{"sequence":1,"expectations_sha256":self.digest},"receipt":self.receipt,"records":self.records,"states":self.states,"bindings":self.bindings,"actions":self.actions})).unwrap();
        file.sync_all().unwrap();std::fs::rename(partial,path).unwrap();
    }
    pub(super) async fn withdrawal(&mut self,c:&mut Client,rx:&mut tokio::sync::mpsc::UnboundedReceiver<(String,Vec<Value>)>,args:Vec<Value>,clock:i64,deadline:i64) {
        let before=session(c);let kwargs=Value::Dict(vec![]);
        let request=marshal::dumps(&Value::tuple([Value::Tuple(args.clone()),kwargs.clone()]));
        let call=Call {request:None,service:"repairableShipMgr",method:"CallItemsWithdrawalRequested",args:&args,kwargs:&kwargs,bound:false,bind_params:None};
        let (sender,mut direct)=tokio::sync::mpsc::unbounded_channel();
        let previous=std::mem::replace(&mut c.notify_tx,sender);
        let result=crate::services::repairable_ship::recovery::withdraw_with_clock(c,&call,move ||clock).await;
        c.notify_tx=previous;
        while let Ok((event,args))=direct.try_recv() {c.notify(&event,args);}
        let reply=result.expect("canonical controlled-clock withdrawal");
        assert_eq!(reply,Value::None);
        let mut action=json!({"id":"withdrawal","kind":"controlled-clock-business-withdrawal","service":call.service,"method":call.method,"args":typed(&Value::Tuple(args.clone())),"kwargs":typed(&kwargs),
            "inputs":{"clock_filetime":clock,"deadline_filetime":deadline},"session_before":before,"session_after":session(c),"error":null,"expected":typed(&Value::None),"notifications":notifications(c,rx)});
        add_bytes(&mut action,"request",&request);add_bytes(&mut action,"marshal",&marshal::dumps(&reply));self.actions.push(action);self.save();
    }
    pub(super) fn finish(self) {assert_eq!(self.records.len(),self.plan.len());self.save();}
}
fn notifications(c: &mut Client, rx: &mut tokio::sync::mpsc::UnboundedReceiver<(String,Vec<Value>)>) -> Vec<Json> {
    let mut actual=vec![];
    for packet in std::mem::take(&mut c.outbox) {
        let infinity_wire::macho::Address::Broadcast {broadcast_id,narrowcast,idtype}=&packet.destination else {panic!("unexpected nonbroadcast notification")};
        let event=broadcast_id.as_text().unwrap();
        let bytes=packet.body[0].items().unwrap()[1].as_bytes().unwrap();
        let mut entry=notice(c,&event,Json::Null,false);
        entry["destination"]=json!({"kind":"broadcast","broadcast_id":event,"narrowcast":narrowcast.items().unwrap().iter().map(|v|v.as_int().unwrap()).collect::<Vec<_>>(),"idtype":idtype.as_text().unwrap()});
        add_bytes(&mut entry,"marshal",bytes);
        add_bytes(&mut entry,"packet",&marshal::dumps(&packet.to_value()));
        actual.push(entry);
    }
    while let Ok((event,args))=rx.try_recv() {
        let value=Value::Tuple(args);let mut entry=notice(c,&event,Json::Null,true);
        add_bytes(&mut entry,"marshal",&marshal::dumps(&Value::tuple([Value::Int(1),value])));actual.push(entry);
    }
    actual
}
fn add_bytes(entry: &mut Json, key: &str, bytes: &[u8]) {
    entry[format!("{key}_hex")]=json!(hex_bytes(bytes));entry[format!("{key}_size")]=json!(bytes.len());entry[format!("{key}_sha256")]=json!(sha256_hex(bytes));
}
