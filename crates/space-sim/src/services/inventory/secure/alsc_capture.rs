//! ALSC root-dispatch capture and isolated station fixture.
//! Mirrors invCache and AuditLogSecureContainerLogViewer using real game.items,
//! secure-container credentials and logs. No native packet transport is claimed.
//! Protocol literals are deliberately independent expected values, not imports
//! from server policy, so a changed policy constant cannot rewrite the oracle.
use crate::{client::Client, services::tests::fixture};
use infinity_core::consts::*;
use infinity_service::call::{Call, CallError, CallResult};
use infinity_storage::dao::items::transfers;
use marshal::Value;
use serde_json::{json, Value as Json};
use sha2::Digest;
use std::{io::Read, path::PathBuf};

/// Client inventorycommon.const flagLocked / flagUnlocked.
pub(super) const LOCKED: i32 = 63;
pub(super) const UNLOCKED: i32 = 64;
/// Client appConst complete five-bit ALSC configuration.
pub(super) const CONFIG: i64 = 31;
/// Client appConst corpRoleEquipmentConfig.
pub(super) const EQUIPMENT: i64 = 1 << 41;
pub(super) const COLUMNS: [&str; 11] = ["logID", "logDate", "containerID", "inventoryMgrLocationID", "locationID", "flagID", "actorID", "actionID", "status", "arg1", "arg2"];
pub(super) fn hex(bytes: &[u8]) -> String { bytes.iter().map(|b| format!("{b:02x}")).collect() }
fn assert_scalar(value: &Value, expected: &Json) {
    match expected {
        Json::Null=>assert_eq!(value,&Value::None),
        Json::Bool(v)=>assert_eq!(value,&Value::Bool(*v)),
        Json::Number(v)=>assert_eq!(value.as_int(),v.as_i64()),
        Json::String(v)=>assert_eq!(value.as_text().as_deref(),Some(v.as_str())),
        Json::Array(v)=>{
            let actual=value.items().expect("sequence wire oracle");assert_eq!(actual.len(),v.len());
            for (a,e) in actual.iter().zip(v) {assert_scalar(a,e);}
        }
        Json::Object(v)=>{
            if v.contains_key("$logs") {return;} // The scenario checks every log field and page relation.
            let Value::Dict(actual)=value else {panic!("dictionary wire oracle")};assert_eq!(actual.len(),v.len());
            for (key,e) in v {assert_scalar(value.get(key).expect("dictionary field"),e);}
        }
    }
}
pub(super) fn wire(value: &Json) -> Value {
    match value {
        Json::Null => Value::None,
        Json::Bool(v) => Value::Bool(*v),
        Json::Number(v) => v.as_i64().map(Value::Int).unwrap_or_else(||Value::Float(v.as_f64().unwrap())),
        Json::String(v) => Value::str(v),
        Json::Array(v) => Value::list(v.iter().map(wire)),
        Json::Object(v) => Value::Dict(v.iter().map(|(k,v)| (Value::str(k),wire(v))).collect()),
    }
}
pub(super) fn ok(id: &str, method: &str, bound: i64, args: Json, result: Json) -> Json {
    json!({"id":id,"service":"invInventory","method":method,"bound":bound,"args":args,"kwargs":{},"result":result})
}
pub(super) fn err(id: &str, method: &str, bound: i64, args: Json, msg: &str, dict: Json) -> Json {
    let mut value=ok(id,method,bound,args,Json::Null);
    value.as_object_mut().unwrap().remove("result");
    value["error"]=json!({"msg":msg,"dict":dict}); value
}
pub(super) fn custom(id: &str, service: &str, method: &str, bound: Json, args: Json, result: Json) -> Json {
    let mut value=ok(id,method,0,args,result); value["service"]=json!(service);value["bound"]=bound;value
}
pub(super) fn bounded() -> Json { json!({"$integer":{"min":1,"max":i64::MAX}}) }
pub(super) fn log(f: &Station, owner: i64, location: i64, flag: i32, action: i64, status: i64, arg1: i64, arg2: i64) -> Json {
    let _=owner;
    json!({"logID":bounded(),"logDate":bounded(),"containerID":f.container,"inventoryMgrLocationID":f.station,
        "locationID":location,"flagID":flag,"actorID":f.rows.character,"actionID":action,"status":status,"arg1":arg1,"arg2":arg2})
}

pub(super) struct Station {
    pub client: Client, pub rows: fixture::Fixture, pub station: i64,
    pub container: i64, pub item: i64, pub type_id: i32, pub container_type: i32,
    peer: tokio::net::TcpStream,
    notices: tokio::sync::mpsc::UnboundedReceiver<(String,Vec<Value>)>,
}
impl Station {
    pub async fn new() -> Self {
        crate::tests::init_config();
        let db=crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
        let rows=fixture::create(&db).await.unwrap();
        let (mut client,peer)=crate::services::tests::client(db.clone(),rows.character).await;
        let station=client.sde.map.stations().find(|s|s.solar_system_id.is_some()).unwrap();
        let system=station.solar_system_id.unwrap(); let station=station.station_id;
        client.session.apply(vec![("stationid",Value::Int(station)),("solarsystemid2",Value::Int(system)),("corpid",Value::Int(1))]);
        let container_type=client.sde.types.iter().find(|t|t.published==Some(true) && t.group_id==Some(GROUP_AUDIT_LOG_SECURE_CONTAINER) && t.capacity.is_some_and(|v|v>0.0)).unwrap().type_id;
        let type_id=client.sde.types.iter().find(|t|t.published==Some(true) && t.category_id==Some(CATEGORY_COMMODITY) && t.volume.is_some_and(|v|v>0.0 && v<1.0)).unwrap().type_id;
        let container=transfers::insert(&db,container_type,rows.character,station,FLAG_HANGAR,1).await.unwrap();
        let item=transfers::insert(&db,type_id,rows.character,station,FLAG_HANGAR,2).await.unwrap();
        let (sender,notices)=tokio::sync::mpsc::unbounded_channel();client.notify_tx=sender;
        client.world.register_pilot(rows.character,client.notify_tx.clone());
        client.world.set_online_session(rows.character,infinity_core::session::OnlineSession::from_session(&client.session));
        Self {client,rows,station,container,item,type_id,container_type,peer,notices}
    }
    pub fn metadata(&self) -> Json {json!({"character":self.rows.character,"station":self.station,"container":self.container,"item":self.item,"type_id":self.type_id,"container_type":self.container_type})}
    pub async fn reconnect(&mut self) {
        let (mut client,peer)=crate::services::tests::client(self.client.db.clone(),self.rows.character).await;
        client.session.apply(vec![("stationid",Value::Int(self.station)),("corpid",self.client.session.get("corpid").clone()),
            ("solarsystemid2",self.client.session.get("solarsystemid2").clone()),("corprole",self.client.session.get("corprole").clone())]);
        client.session.sid=self.client.session.sid+1;
        let (sender,notices)=tokio::sync::mpsc::unbounded_channel();client.notify_tx=sender;
        client.world.register_pilot(self.rows.character,client.notify_tx.clone());
        client.world.set_online_session(self.rows.character,infinity_core::session::OnlineSession::from_session(&client.session));
        self.client=client;self.peer=peer;self.notices=notices;
    }
    pub async fn state(&self) -> (i64,i32,i64) {
        let row=infinity_service::items::load_items(&self.client.db,&self.client.sde,infinity_storage::dao::items::loading::ItemQuery::Id(self.item)).await.unwrap().pop().unwrap();
        (row.location_id,row.flag_id,row.quantity)
    }
    pub async fn cleanup(self) {fixture::cleanup(&self.client.db,self.rows).await.unwrap();drop(self.peer);}
}

pub(super) struct Capture { directory: Option<PathBuf>, name: String, expected: Json, actual: Json }
impl Capture {
    pub fn new(name: &str, fixture: Json, records: Vec<Json>) -> Self {
        let directory=std::env::var_os("ALSC_CAPTURE_DIR").map(PathBuf::from);
        let exact=if name=="personal" {"services::inventory::secure::alsc_tests::personal_password_lock_audit_pagination_and_cold_recovery"} else {"services::inventory::secure::alsc_tests::corporate_office_equipment_and_hangar_authority"};
        let expected=json!({"schema":"audit-log-secure-containers-expectations-v1","scenario":name,"exact":exact,"fixture":fixture,"records":records,
            "constants":{"config":CONFIG,"locked":LOCKED,"unlocked":UNLOCKED,"page_limit":50,"log_columns":COLUMNS},
            "config":CONFIG,"flags":{"locked":LOCKED,"unlocked":UNLOCKED},"log_columns":COLUMNS,"page_limit":50,
            "actions":{"assemble":1,"repackage":2,"set_name":3,"move":4,"set_password":5,"add":6,"lock":7,"unlock":8,"enter_password":9,"configure":10}});
        let bytes=serde_json::to_vec(&expected).unwrap();
        let digest=infinity_core::hash::sha256_hex(&bytes);
        let receipt=directory.as_ref().map(|_| {
            let source:Json=serde_json::from_str(&std::env::var("ALSC_CAPTURE_SOURCE").expect("capture source receipt")).unwrap();
            let mut binary=std::fs::File::open(std::env::current_exe().unwrap()).unwrap();let mut hash=sha2::Sha256::new();let mut buffer=[0;16384];
            loop {let n=binary.read(&mut buffer).unwrap();if n==0 {break;}hash.update(&buffer[..n]);}
            json!({"source":source,"binary":hex(&hash.finalize()),"argv":std::env::args().collect::<Vec<_>>(),"run_id":std::env::var("ALSC_CAPTURE_RUN").expect("capture run identity")})
        });
        let actual=json!({"schema":"audit-log-secure-containers-production-capture-v1","kind":"audit_log_secure_containers_production_probe",
            "scenario":name,"run_id":std::env::var("ALSC_CAPTURE_RUN").unwrap_or_else(|_|format!("{}-{name}",std::process::id())),
            "boundary":"root-dispatch","fixture":fixture,"expectations_sha256":digest,"first_action":{"sequence":1,"expectations_sha256":digest},"receipt":receipt,"records":[]});
        if let Some(dir)=&directory {
            use std::io::Write;
            let mut file=std::fs::OpenOptions::new().write(true).create_new(true).open(dir.join(format!("{name}.expectations.json"))).unwrap();
            file.write_all(&bytes).unwrap();file.sync_all().unwrap();
        }
        let value=Self {directory,name:name.into(),expected,actual};value.save();value
    }
    fn save(&self) {
        if let Some(dir)=&self.directory {
            let path=dir.join(format!("{}.capture.json",self.name));let temp=path.with_extension("partial");
            let file=std::fs::File::create(&temp).unwrap();serde_json::to_writer_pretty(&file,&self.actual).unwrap();file.sync_all().unwrap();std::fs::rename(temp,path).unwrap();
        }
    }
    pub async fn call(&mut self, f: &mut Station, id: &str, override_args: Option<Vec<Value>>) -> CallResult {
        let plan=self.expected["records"].as_array().unwrap().iter().find(|r|r["id"]==id).expect("pre-authored RPC").clone();
        let args=override_args.unwrap_or_else(||plan["args"].as_array().unwrap().iter().map(wire).collect());
        let kwargs=wire(&plan["kwargs"]);
        let bound=if plan["bound"].is_null() {None} else {Some(match &plan["bound"] {Json::Array(v)=>Value::tuple(v.iter().map(wire)),v=>Value::tuple([wire(v)])})};
        let call=Call {request:None,service:plan["service"].as_str().unwrap(),method:plan["method"].as_str().unwrap(),args:&args,kwargs:&kwargs,bound:bound.is_some(),bind_params:bound.as_ref()};
        let sequence=self.actual["records"].as_array().unwrap().len()+1;
        let mut record=json!({"id":id,"sequence":sequence,"service":call.service,"method":call.method,"bound":plan["bound"],"args_hex":hex(&marshal::dumps(&Value::Tuple(args.clone()))),"kwargs_hex":hex(&marshal::dumps(&kwargs)),"notifications":[]});
        self.actual["records"].as_array_mut().unwrap().push(record.clone());self.save();
        let result=crate::services::dispatch(&mut f.client,&call).await;
        match &result {
            Ok(value)=>record["result_hex"]=json!(hex(&marshal::dumps(value))),
            Err(CallError::User{msg,dict})=>record["error_hex"]=json!(hex(&marshal::dumps(&Value::tuple([Value::str(msg),Value::Dict(dict.iter().map(|(k,v)|(Value::str(k),v.clone())).collect())])))),
            Err(error)=>record["internal_error"]=json!(format!("{error:?}")),
        }
        let notices=record["notifications"].as_array_mut().unwrap();
        for packet in std::mem::take(&mut f.client.outbox) {
            if let infinity_wire::macho::Address::Broadcast{broadcast_id,..}=&packet.destination {
                let envelope=packet.body[0].items().unwrap();let payload=marshal::loads(envelope[1].as_bytes().unwrap()).unwrap();
                notices.push(json!({"event":broadcast_id.as_text().unwrap(),"marshal_hex":hex(&marshal::dumps(&payload.items().unwrap()[1]))}));
            }
        }
        while let Ok((event,args))=f.notices.try_recv() {notices.push(json!({"event":event,"marshal_hex":hex(&marshal::dumps(&Value::Tuple(args)))}));}
        self.actual["records"][sequence-1]=record;self.save();
        match &result {
            Ok(value)=>{assert!(plan.get("error").is_none(),"expected refusal {id}");assert_scalar(value,&plan["result"]);},
            Err(CallError::User{msg,dict})=>{
                assert_eq!(Some(msg.as_str()),plan["error"]["msg"].as_str(),"refusal {id}");
                let actual=Value::Dict(dict.iter().map(|(k,v)|(Value::str(k),v.clone())).collect());
                assert_scalar(&actual,&plan["error"]["dict"]);
            }
            Err(error)=>panic!("unexpected internal RPC failure {id}: {error:?}"),
        }
        result
    }
    pub fn item_notice(&self, id: &str, item: i64, old: i32, new: i32) {
        let record=self.actual["records"].as_array().unwrap().iter().find(|r|r["id"]==id).unwrap();
        assert!(record["notifications"].as_array().unwrap().iter().any(|n| {
            if n["event"]!="OnItemChange" {return false;}
            let text=n["marshal_hex"].as_str().unwrap();let bytes=(0..text.len()).step_by(2).map(|i|u8::from_str_radix(&text[i..i+2],16).unwrap()).collect::<Vec<_>>();
            let value=marshal::loads(&bytes).unwrap();let args=value.items().unwrap();
            let descriptor=infinity_service::values::item_descriptor();
            descriptor.get(&args[0],"itemID")==Some(Value::Int(item)) && descriptor.get(&args[0],"flagID")==Some(Value::Int(i64::from(new)))
                && args[1].items().is_none() && match &args[1] {Value::Dict(values)=>values.iter().any(|(k,v)|k.as_int()==Some(i64::from(IX_FLAG)) && v.as_int()==Some(i64::from(old))),_=>false}
        }),"real OnItemChange {id}");
    }
    pub fn finish(&self) {assert_eq!(self.actual["records"].as_array().unwrap().len(),self.expected["records"].as_array().unwrap().len());self.save();}
}
