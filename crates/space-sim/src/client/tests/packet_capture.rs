//! Pre-action independent oracles and lossless TCP marshal payload receipts.
//! No reply or notice supplies its own expected value. Captured transport
//! payloads are decoded by the native consumer separately from these assertions.
use super::*;
use serde_json::{json, Value as Json};
use infinity_core::hash::sha256_hex;
use std::{io::{Read, Write}, path::PathBuf};
use sha2::Digest;
use infinity_wire::framing::{read_frame, write_frame};
use tokio::net::TcpStream;
pub(super) const WAIT: std::time::Duration = std::time::Duration::from_secs(45);

#[derive(Clone, Copy)]
pub(super) struct Policy {
    pub directory: &'static str, pub source: &'static str, pub expectations: &'static str,
    pub production_schema: &'static str, pub expectations_schema: &'static str,
}
pub(super) const SAFE_LOGOFF: Policy = Policy {
    directory: "SAFE_LOGOFF_CAPTURE_DIR", source: "SAFE_LOGOFF_SOURCE_RECEIPT",
    expectations: "SAFE_LOGOFF_EXPECTATIONS_JSON",
    production_schema: "safe-ship-logoff-production-capture-v1",
    expectations_schema: "safe-ship-logoff-expectations-v1",
};
pub(super) fn hex(bytes: &[u8]) -> String { bytes.iter().map(|b| format!("{b:02x}")).collect() }
fn put_new(path: PathBuf, bytes: &[u8]) {
    let mut file = std::fs::OpenOptions::new().write(true).create_new(true).open(path).unwrap();
    file.write_all(bytes).unwrap(); file.sync_all().unwrap();
}
pub(super) fn primitive(value: &Value) -> Json {
    match value {
        Value::None => Json::Null, Value::Int(v) => json!(v), Value::Bool(v) => json!(v),
        Value::Float(v) => json!(v), Value::Unicode(v) => json!(v),
        Value::Bytes(v) => json!(std::str::from_utf8(v).unwrap()),
        Value::List(v) | Value::Tuple(v) => Json::Array(v.iter().map(primitive).collect()),
        Value::Dict(entries) => Json::Object(entries.iter().map(|(key, value)|
            (key.as_text().unwrap().into_owned(), primitive(value))).collect()),
        _ => panic!("nonprimitive topic value {value:?}"),
    }
}
pub(super) struct Plan { records: Vec<Json> }
impl Plan {
    pub fn new() -> Self { Self { records: vec![] } }
    pub fn call(&mut self, id: &str, account: i64, method: &str, expected: Json) {
        let call_id = i64::try_from(self.records.len()).unwrap() + 100;
        for kind in ["request", "reply"] {
            self.records.push(json!({"id":id,"kind":kind,"stream":account.to_string(),"service":"ship","method":method,"call_id":call_id,"args":[],"kwargs":{},"expected":expected}));
        }
    }
    /// Retain real service traffic whose independent oracle is a separate
    /// pre-action state contract, rather than an exact whole reply literal.
    #[cfg(all(feature = "tests-space", feature = "tests-effects", feature = "tests-ships"))]
    pub fn exchange(&mut self, id: &str, account: i64, service: &str, method: &str, args: Json) {
        let call_id = i64::try_from(self.records.len()).unwrap() + 100;
        for kind in ["request", "reply"] {
            self.records.push(json!({"id":id,"kind":kind,"stream":account.to_string(),
                "service":service,"method":method,"call_id":call_id,"args":args,"kwargs":{}}));
        }
    }
    pub fn notice(&mut self, account: i64, index: usize, name: &str, args: Json) {
        self.records.push(json!({"id":format!("notice-{index}"),"kind":"notification","stream":account.to_string(),"name":name,"args":args}));
    }
    pub fn started(&mut self, account: i64, index: usize, bounds: [i64; 2]) {
        self.notice(account,index,"OnSafeLogoffTimerStarted",json!({"deadline_filetime_min":bounds[0],"deadline_filetime_max":bounds[1]}));
    }
    pub fn state(&mut self, id: &str, account: i64, observed: Json) {
        self.records.push(json!({"id":id,"kind":"state","stream":account.to_string(),"observed":observed}));
    }
    #[cfg(feature = "tests-ships")]
    pub fn rpc(&mut self, id: &str, account: i64, method: &str, args: Json, expected: Json) {
        let call_id = i64::try_from(self.records.len()).unwrap() + 100;
        for kind in ["request", "reply"] {
            self.records.push(json!({"id":id,"kind":kind,"stream":account.to_string(),"service":"ship","method":method,"call_id":call_id,"args":args,"kwargs":{},"expected":expected}));
        }
    }
    #[cfg(feature = "tests-ships")]
    pub fn refusal(&mut self, id: &str, account: i64, method: &str, args: Json, text: &str) {
        self.rpc(id, account, method, args, Json::Null);
        let error = self.records.last_mut().unwrap();
        error["kind"] = json!("error");
        error["packet_fields"] = json!({"originalCommand":cmd::CALL_REQ,"code":ERR_WRAPPEDEXCEPTION});
        error["exception"] = json!({"msg":"CustomNotify","dict":{"notify":text}});
    }
    #[cfg(feature = "tests-ships")]
    pub fn slim(&mut self, account: i64, index: usize, ship: i64, deadline: Json) {
        self.notice(account,index,"OnSlimItemChange",json!({"item_id":ship,"slim":{"selfDestructTime":deadline}}));
        self.records.last_mut().unwrap()["transport_name"] = json!("DoDestinyUpdate");
    }
    #[cfg(feature = "tests-ships")]
    pub fn session(&mut self, id: &str, account: i64, sid: i64, change: Json) {
        self.records.push(json!({"id":id,"kind":"session","stream":account.to_string(),"packet_fields":{"sid":sid,"change":[0,change]}}));
    }
}
pub(super) struct Capture {
    directory: Option<PathBuf>, scenario: &'static str, run_id: String, receipt: Json,
    policy: Policy,
    digest: String, expected: Vec<Json>, records: Vec<Json>, auxiliary_frames: Vec<Json>,
    retain_notifications: bool,
}
impl Capture {
    pub fn freeze(policy: Policy, scenario: &'static str, exact: &str, plan: Plan) -> Self {
        let directory = std::env::var_os(policy.directory).map(PathBuf::from);
        let source = directory.as_ref().map(|_| {
            serde_json::from_slice::<Json>(&std::fs::read(std::env::var_os(policy.source).expect("source receipt required")).unwrap()).unwrap()
        });
        let run_id = source.as_ref().map(|s| s["run_id"].as_str().unwrap().to_owned()).unwrap_or_else(||format!("{scenario}-{}",std::process::id()));
        let receipt = source.map(|source| {
            for (key,len) in [("base_sha",40),("head_sha",40),("dirty_diff_sha256",64)] {
                let s=source[key].as_str().unwrap(); assert_eq!(s.len(),len);
                assert!(s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)));
            }
            let argv: Vec<_> = std::env::args().collect();
            assert_eq!(source["producer_argv"], json!(argv));
            for key in ["producer_command","wip_summary"] { assert!(source[key].is_string()); }
            assert!(!run_id.is_empty());
            let binary=std::env::current_exe().unwrap();
            assert_eq!(PathBuf::from(source["binary_path"].as_str().unwrap()).canonicalize().unwrap(),binary.canonicalize().unwrap());
            assert_eq!(PathBuf::from(&argv[0]).canonicalize().unwrap(),binary.canonicalize().unwrap());
            let mut file=std::fs::File::open(binary).unwrap(); let mut hash=sha2::Sha256::new(); let mut buf=[0;16384];
            loop { let n=file.read(&mut buf).unwrap(); if n==0 { break; } hash.update(&buf[..n]); }
            json!({"source":source,"binary":hex(&hash.finalize()),"argv":argv,"run_id":run_id})
        }).unwrap_or(Json::Null);
        let oracle=json!({"schema":policy.expectations_schema,"scenario":scenario,"run_id":run_id,"exact":exact,"records":plan.records});
        let bytes=if let Some(path)=std::env::var_os(policy.expectations) {
            let bytes=std::fs::read(path).unwrap(); let supplied: Json=serde_json::from_slice(&bytes).unwrap();
            for key in ["schema","scenario","run_id","exact","records"] { assert_eq!(supplied[key],oracle[key],"frozen oracle {key}"); }
            bytes
        } else { serde_json::to_vec_pretty(&oracle).unwrap() };
        let digest=sha256_hex(&bytes);
        if let Some(dir)=&directory {
            put_new(dir.join(format!("{scenario}.expectations.json")),&bytes);
            put_new(dir.join(format!("{scenario}.freeze.sha256")),digest.as_bytes());
        }
        Self { directory,scenario,run_id,receipt,digest,expected:plan.records,records:vec![],auxiliary_frames:vec![],policy,retain_notifications:false }
    }
    /// Preserve all broadcasts, including unrelated frames, in socket order.
    #[cfg(all(feature = "tests-space", feature = "tests-effects", feature = "tests-ships"))]
    pub fn retain_notifications(&mut self) { self.retain_notifications = true; }
    fn oracle(&self,id:&str,kind:&str,account:i64)->&Json {
        self.expected.iter().find(|e| e["id"]==id && e["kind"]==kind && e["stream"]==account.to_string()).expect("unplanned topic record")
    }
    pub fn call_id(&self,id:&str,account:i64)->i64 { self.oracle(id,"request",account)["call_id"].as_i64().unwrap() }
    fn push(&mut self, mut record:Json) {
        assert!(!self.records.iter().any(|r| r["id"]==record["id"] && r["kind"]==record["kind"] && r["stream"]==record["stream"]),"duplicate capture record");
        record["sequence"]=json!(self.records.len()+1); record["expectations_sha256"]=json!(self.digest);
        self.records.push(record); self.save();
    }
    pub fn packet(&mut self,id:&str,kind:&str,account:i64,bytes:&[u8],inner:Option<&Value>) {
        let mut record=self.oracle(id,kind,account).clone();
        if kind=="reply" && record.get("expected").is_some() {
            assert_eq!(primitive(inner.unwrap()),record["expected"],"{id} reply");
        }
        record["packet_marshal_hex"]=json!(hex(bytes)); record["packet_marshal_size"]=json!(bytes.len()); record["packet_marshal_sha256"]=json!(sha256_hex(bytes));
        if let Some(inner)=inner { Self::value(&mut record,inner); }
        self.push(record);
    }
    fn value(record:&mut Json,value:&Value) {
        let bytes=marshal::dumps(value); record["marshal_hex"]=json!(hex(&bytes)); record["marshal_size"]=json!(bytes.len()); record["marshal_sha256"]=json!(sha256_hex(&bytes));
    }
    pub fn notice(&mut self,account:i64,index:usize,name:&str,args:&[Value],bytes:&[u8]) {
        let id=format!("notice-{index}"); let mut record=self.oracle(&id,"notification",account).clone();
        assert_eq!(record["name"],name);
        let value=Value::Tuple(args.to_vec());
        if name=="OnSafeLogoffTimerStarted" {
            let [Value::Int(deadline)]=args else { panic!("invalid deadline tuple") };
            assert!(*deadline>=record["args"]["deadline_filetime_min"].as_i64().unwrap() && *deadline<=record["args"]["deadline_filetime_max"].as_i64().unwrap());
        } else { assert_eq!(primitive(&value),record["args"]); }
        record["packet_marshal_hex"]=json!(hex(bytes)); record["packet_marshal_size"]=json!(bytes.len()); record["packet_marshal_sha256"]=json!(sha256_hex(bytes));
        Self::value(&mut record,&value); self.push(record);
    }
    pub fn state(&mut self,id:&str,account:i64,observed:Json) {
        let record=self.oracle(id,"state",account).clone(); assert_eq!(record["observed"],observed,"{id}"); self.push(record);
    }
    pub fn auxiliary(&mut self,kind:&str,account:i64,service:&str,method:&str,call_id:i64,bytes:&[u8]) {
        self.auxiliary_frames.push(json!({"sequence":self.auxiliary_frames.len()+1,"after_topic_sequence":self.records.len(),"kind":kind,"stream":account.to_string(),"service":service,"method":method,"call_id":call_id,"expectations_sha256":self.digest,"packet_marshal_hex":hex(bytes),"packet_marshal_size":bytes.len(),"packet_marshal_sha256":sha256_hex(bytes)}));
        self.save();
    }
    fn save(&self) {
        let Some(dir)=&self.directory else { return };
        let value=json!({"schema":self.policy.production_schema,"scenario":self.scenario,"run_id":self.run_id,"receipt":self.receipt,"expectations_sha256":self.digest,"first_action":{"sequence":1,"expectations_sha256":self.digest},"records":self.records,"auxiliary_frames":self.auxiliary_frames});
        let path=dir.join(format!("{}.capture.json",self.scenario)); let partial=path.with_extension("partial");
        let file=std::fs::File::create(&partial).unwrap(); serde_json::to_writer_pretty(&file,&value).unwrap(); file.sync_all().unwrap(); std::fs::rename(partial,path).unwrap();
    }
    pub fn finish(self) { assert_eq!(self.records.len(),self.expected.len(),"missing planned evidence"); self.save(); }
    #[cfg(feature = "tests-ships")]
    fn error(&mut self, id: &str, account: i64, bytes: &[u8], packet: &Packet) {
        let record = self.oracle(id,"error",account);
        assert_eq!(packet.body[0].as_int(),Some(cmd::CALL_REQ));
        assert_eq!(packet.body[1].as_int(),Some(ERR_WRAPPEDEXCEPTION));
        let exception = &record["exception"];
        let expected = infinity_service::values::user_error(exception["msg"].as_str().unwrap(),
            vec![("notify".into(), Value::unicode(exception["dict"]["notify"].as_str().unwrap()))]);
        let payload = packet.body[2].items().unwrap();
        assert_eq!(payload.len(),1);
        assert_eq!(marshal::loads(payload[0].as_bytes().unwrap()).unwrap(),expected);
        self.packet(id,"error",account,bytes,None);
    }
    #[cfg(feature = "tests-ships")]
    pub fn has_record(&self, id: &str, kind: &str, account: i64) -> bool {
        self.records.iter().any(|r|r["id"]==id && r["kind"]==kind && r["stream"]==account.to_string())
    }
    #[cfg(feature = "tests-ships")]
    fn observe(&mut self, account: i64, name: &str, args: &[Value], bytes: &[u8]) {
        let record = self.expected.iter().find(|r| r["kind"]=="notification" && r["name"]==name
            && r["stream"]==account.to_string()
            && !self.has_record(r["id"].as_str().unwrap(),"notification",account)
            && (name!="OnSlimItemChange" || args.first().and_then(Value::as_int)==r["args"]["item_id"].as_i64())
            && (name!="OnRemoteMessage" || args.first().and_then(Value::as_text).as_deref()==r["args"][0].as_str()));
        let Some(mut record) = record.cloned() else { return };
        if name=="OnSlimItemChange" {
            use infinity_service::values::value_field;
            assert_eq!(value_field(&args[1],"itemID").and_then(Value::as_int),args[0].as_int());
            let deadline=value_field(&args[1],"selfDestructTime");
            let expected=&record["args"]["slim"]["selfDestructTime"];
            if expected.is_null() { assert!(deadline.is_none_or(Value::is_none)); }
            else {
                let stamp=deadline.unwrap().as_int().unwrap();
                assert!((expected["min"].as_i64().unwrap()..=expected["max"].as_i64().unwrap()).contains(&stamp));
            }
        } else { assert_expected(&record["args"],&primitive(&Value::Tuple(args.to_vec()))); }
        Self::value(&mut record,&Value::Tuple(args.to_vec()));
        record["packet_marshal_hex"]=json!(hex(bytes)); record["packet_marshal_size"]=json!(bytes.len()); record["packet_marshal_sha256"]=json!(sha256_hex(bytes));
        self.push(record);
    }
    #[cfg(feature = "tests-ships")]
    fn session_packet(&mut self, account: i64, packet: &Packet, bytes: &[u8]) {
        let record=self.expected.iter().find(|r| r["kind"]=="session" && r["stream"]==account.to_string()
            && !self.has_record(r["id"].as_str().unwrap(),"session",account));
        if let Some(record)=record.cloned() {
            assert_eq!(packet.body[0].as_int(),record["packet_fields"]["sid"].as_i64());
            let actual=primitive(&packet.body[1]);
            assert_expected(&record["packet_fields"]["change"],&actual);
            self.packet(record["id"].as_str().unwrap(),"session",account,bytes,None);
        }
    }
}
pub(super) struct Peer {
    pub account:i64, pub(super) character:i64, pub(super) ship:i64, pub(super) sid:i64,
    pub(super) socket:Option<TcpStream>, pub(super) run:Option<crate::client::lifecycle::SessionRun>,
    pub(super) next_call:i64, pub notice_index:usize, pub notices:Vec<(String,Vec<Value>)>,
}
impl Peer {
    pub(super) async fn connect(db: &Db, sde: &Arc<infinity_sde::Sde>, world: &Arc<crate::space::World>,
        cfg: &Arc<Config>, fixture: &crate::services::tests::fixture::ShipFixture, sid: i64) -> Self {
        let login=Login { user_id:fixture.account,user_name:"space-countdown-fixture".into(),role:0,
            client_id:fixture.account,session_id:sid,language_id:"EN".into() };
        let (_listener,socket,client)=crate::services::tests::connected_client(db.clone(),sde.clone(),world.clone(),cfg.clone(),login).await;
        let mut registration=crate::live_sessions::register(fixture.account,false).unwrap();
        registration.wait_for_predecessor().await;
        let run=client.run(registration);
        Self { account:fixture.account,character:fixture.character,ship:fixture.ship,sid,
            socket:Some(socket),run:Some(run),next_call:1,notice_index:0,notices:vec![] }
    }
    pub(super) async fn read(&mut self,mut capture:Option<&mut Capture>)->Option<(Packet,Vec<u8>)> {
        let frame=tokio::time::timeout(WAIT,read_frame(self.socket.as_mut().unwrap())).await.expect("TCP read timed out").unwrap()?;
        let bytes=frame.payload;
        let value=marshal::loads(&bytes).unwrap(); let packet=Packet::from_value(&value).unwrap();
        if let Address::Broadcast { broadcast_id,.. }=&packet.destination {
            if let Some(capture)=capture.as_mut().filter(|c|c.retain_notifications) {
                capture.auxiliary("notification",self.account,"",broadcast_id.as_text().as_deref().unwrap_or(""),0,&bytes);
                let envelope=packet.body.first().unwrap().items().unwrap();
                let decoded=marshal::loads(envelope[1].as_bytes().unwrap()).unwrap();
                let tuple=decoded.items().unwrap();
                self.notices.push((broadcast_id.as_text().unwrap().into_owned(),
                    tuple[1].items().unwrap().to_vec()));
                if broadcast_id.as_text().as_deref()==Some("DoDestinyUpdate") {
                    for event in tuple[1].items().unwrap()[0].items().unwrap() {
                        let fields=event.items().unwrap();
                        let call=fields[1].items().unwrap();
                        self.notices.push((call[0].as_text().unwrap().into_owned(),
                            call[1].items().unwrap().to_vec()));
                    }
                }
            }
            if let Some(name)=broadcast_id.as_text().filter(|n|n.starts_with("OnSafeLogoff")) {
                let name=name.into_owned();
                let envelope=packet.body.first().unwrap().items().unwrap();
                let decoded=marshal::loads(envelope[1].as_bytes().unwrap()).unwrap();
                let tuple=decoded.items().unwrap(); assert_eq!(tuple[0].as_int(),Some(1));
                let args=tuple[1].items().unwrap().to_vec();
                self.notice_index+=1;
                if let Some(capture)=capture.as_mut() { capture.notice(self.account,self.notice_index,&name,&args,&bytes); }
                self.notices.push((name,args));
            }
            #[cfg(feature = "tests-ships")]
            if let (Some(capture),Some(name))=(capture.as_mut(),broadcast_id.as_text()) {
                let envelope=packet.body.first().unwrap().items().unwrap();
                let decoded=marshal::loads(envelope[1].as_bytes().unwrap()).unwrap();
                let tuple=decoded.items().unwrap();
                let args=tuple[1].items().unwrap();
                if name=="DoDestinyUpdate" {
                    for event in args[0].items().unwrap() {
                        let event=event.items().unwrap(); let call=event[1].items().unwrap();
                        if call[0].as_text().as_deref()==Some("OnSlimItemChange") {
                            capture.observe(self.account,"OnSlimItemChange",call[1].items().unwrap(),&bytes);
                        }
                    }
                } else if name=="OnRemoteMessage" {
                    capture.observe(self.account,&name,args,&bytes);
                }
            }
        }
        #[cfg(feature = "tests-ships")]
        if packet.command==cmd::SESSIONCHANGENOTIFICATION {
            if let Some(capture)=capture.as_mut() { capture.session_packet(self.account,&packet,&bytes); }
        }
        Some((packet,bytes))
    }
    pub(super) async fn request(&mut self,service:&str,method:&str,args:Vec<Value>,call_id:i64,mut topic:Option<(&str,&mut Capture)>)->Packet {
        let source=Address::Client { client_id:self.account,call_id:Value::Int(call_id),service:None };
        let packet=super::panic_containment::call_req(source.clone(),self.account,service,method,args);
        let bytes=marshal::dumps(&packet.to_value());
        if let Some((id,capture))=topic.as_mut() { capture.packet(id,"request",self.account,&bytes,None); }
        tokio::time::timeout(WAIT,write_frame(self.socket.as_mut().unwrap(),&bytes)).await.expect("request write timed out").unwrap();
        tokio::time::timeout(WAIT,async {
            loop {
                let (packet,bytes)=self.read(topic.as_mut().map(|(_,c)|&mut **c)).await.expect("EOF before reply");
                if packet.destination==source && matches!(packet.command,cmd::CALL_RSP|cmd::ERRORRESPONSE) {
                    #[cfg(feature = "tests-ships")]
                    if packet.command==cmd::ERRORRESPONSE {
                        if let Some((id,capture))=topic.as_mut() { capture.error(id,self.account,&bytes,&packet); break packet; }
                    }
                    assert_eq!(packet.command,cmd::CALL_RSP,"real {service}.{method} refused: {packet:?}");
                    if let Some((id,capture))=topic.as_mut() {
                        let inner=marshal::loads(packet.body[0].as_bytes().unwrap()).unwrap();
                        capture.packet(id,"reply",self.account,&bytes,Some(&inner));
                    }
                    break packet;
                }
            }
        }).await.expect("RPC did not finish within bound")
    }
    pub async fn action(&mut self,service:&str,method:&str,args:Vec<Value>,capture:&mut Capture) {
        self.next_call+=1;
        // Action requests are real RPCs; their unrelated return values are not
        // native safe-logoff consumer input. Safe notices still retain raw bytes.
        let call_id=self.next_call;
        let source=Address::Client { client_id:self.account,call_id:Value::Int(call_id),service:None };
        let packet=super::panic_containment::call_req(source.clone(),self.account,service,method,args);
        let bytes=marshal::dumps(&packet.to_value());
        capture.auxiliary("request",self.account,service,method,call_id,&bytes);
        tokio::time::timeout(WAIT,write_frame(self.socket.as_mut().unwrap(),&bytes)).await.expect("action write timed out").unwrap();
        tokio::time::timeout(WAIT,async {
            loop {
                let (p,raw)=self.read(Some(&mut *capture)).await.expect("action closed TCP");
                if p.destination==source && matches!(p.command,cmd::CALL_RSP|cmd::ERRORRESPONSE) {
                    capture.auxiliary("reply",self.account,service,method,call_id,&raw);
                    assert_eq!(p.command,cmd::CALL_RSP,"action refused: {p:?}"); break;
                }
            }
        }).await.expect("action timed out");
    }
    pub async fn until_notices(&mut self,count:usize,capture:&mut Capture) {
        tokio::time::timeout(WAIT,async { while self.notices.len()<count { self.read(Some(&mut *capture)).await.expect("EOF before notification"); } }).await.expect("notification timed out");
    }
    pub async fn finish_run(&mut self) {
        tokio::time::timeout(WAIT,self.run.take().unwrap()).await.expect("SessionRun finish timed out").expect("SessionRun cleanup failed");
    }
    pub async fn close(mut self) {
        if let Some(mut socket) = self.socket.take() {
            use tokio::io::AsyncWriteExt;
            tokio::time::timeout(WAIT, async {
                socket.shutdown().await.unwrap();
                while read_frame(&mut socket).await.unwrap().is_some() {}
            }).await.expect("graceful peer shutdown timed out");
        }
        self.finish_run().await;
    }
}
#[cfg(feature = "tests-ships")]
fn assert_expected(expected: &Json, actual: &Json) {
    if let Some(predicate)=expected.get("$integer") {
        assert_eq!(expected.as_object().unwrap().len(),1);
        assert_eq!(predicate.as_object().unwrap().len(),2);
        let actual=actual.as_i64().expect("nonboolean integer");
        let min=predicate["min"].as_i64().unwrap();
        assert!(actual>=min);
        if let Some(max)=predicate.get("max") {
            let max=max.as_i64().unwrap();
            assert!(min<=max);
            assert!(actual<=max);
        } else { assert_ne!(actual,predicate["not"].as_i64().unwrap()); }
    } else if let Some(fields)=expected.as_object() {
        assert_eq!(fields.len(),actual.as_object().unwrap().len());
        for (key,value) in fields { assert_expected(value,&actual[key]); }
    } else if let Some(values)=expected.as_array() {
        assert_eq!(values.len(),actual.as_array().unwrap().len());
        for (value,actual) in values.iter().zip(actual.as_array().unwrap()) { assert_expected(value,actual); }
    } else { assert_eq!(expected,actual); }
}
