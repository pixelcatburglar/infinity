//! Frozen independent expectations and original production bytes for project consumers.
//! Follows the crate-choice capture's write-once receipt convention. This adapter
//! only describes the project's native ABI; gameplay and recipient authority stay
//! in the real gateway, inventory service and notice transports.
use std::{collections::{BTreeMap, BTreeSet}, path::PathBuf};
use prost::Message;
use prost_reflect::{DynamicMessage, ReflectMessage, Value as Proto};
use serde_json::{json, Value};

/// Each isolated test process owns its own receipt and capture directory. The
/// parent's real runner is retained as ancestry, never relabelled as this argv.
pub(super) fn child(exact:&str)->std::process::Command{
    let exe=std::env::current_exe().unwrap();
    let args=["--exact",exact,"--ignored","--nocapture","--test-threads=1"];
    let mut command=std::process::Command::new(&exe);command.args(args);
    let freelance = exact.starts_with("services::projects::tests::freelance::");
    let receipt_env = if freelance {"FREELANCE_PROJECTS_CAPTURE_RECEIPT"} else {"CORPORATION_PROJECTS_CAPTURE_RECEIPT"};
    let directory_env = if freelance {"FREELANCE_PROJECTS_CAPTURE_DIR"} else {"CORPORATION_PROJECTS_CAPTURE_DIR"};
    if let Ok(text)=std::env::var(receipt_env){
        let mut receipt:Value=serde_json::from_str(&text).unwrap();
        let parent=json!({"run":receipt["run"],"binary":receipt["binary"],"producer_command":receipt["source"]["producer_command"]});
        let token=crate::handshake::random_u64();let parent_run=parent["run"].as_str().unwrap();
        receipt["run"]=json!(format!("{parent_run}:child-{token:016x}"));
        receipt["parent"]=parent;
        let exe=exe.to_str().expect("capture command requires a UTF-8 executable path").replace('\'',"'\\''");
        let exact=exact.replace('\'',"'\\''");
        receipt["source"]["producer_command"]=json!(format!("'{exe}' --exact '{exact}' --ignored --nocapture --test-threads=1"));
        command.env(receipt_env,serde_json::to_string(&receipt).unwrap());
        if let Some(directory)=std::env::var_os(directory_env){
            let directory=PathBuf::from(directory).join(format!("child-{token:016x}"));std::fs::create_dir(&directory).unwrap();
            command.env(directory_env,&directory);
            eprintln!("corporation project child run={} capture={} command={}",receipt["run"],directory.display(),receipt["source"]["producer_command"]);
        }
    }else{assert!(std::env::var_os(directory_env).is_none(),"a capture child requires its real parent receipt");}
    command
}

pub(super) fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes { write!(&mut text, "{byte:02x}").unwrap(); }
    text
}

/// Used only on independently constructed messages, never observed responses.
pub(super) fn projection(message: &DynamicMessage) -> Value {
    let descriptor = message.descriptor();
    let mut fields = serde_json::Map::new();
    let mut present = Vec::new();
    for field in descriptor.fields() {
        if message.has_field(&field) { present.push(field.name().to_owned()); }
        let value = if field.is_map() {
            panic!("project capture requires an explicit map projection for {}", field.full_name());
        } else if matches!(field.kind(), prost_reflect::Kind::Message(_))
            && !field.is_list() && !message.has_field(&field) {
            Value::Null
        } else { scalar(message.get_field(&field).as_ref()) };
        fields.insert(field.name().to_owned(), value);
    }
    present.sort();
    let oneofs: serde_json::Map<String, Value> = descriptor.oneofs().map(|oneof| {
        let selected = oneof.fields().find(|field| message.has_field(field));
        (oneof.name().to_owned(), selected.map_or(Value::Null, |field| json!(field.name())))
    }).collect();
    json!({"fields":fields,"present":present,"oneofs":oneofs})
}
fn scalar(value: &Proto) -> Value {
    match value {
        Proto::Bool(v) => json!(v), Proto::I32(v) => json!(v), Proto::I64(v) => json!(v),
        Proto::U32(v) => json!(v), Proto::U64(v) => json!(v), Proto::EnumNumber(v) => json!(v),
        Proto::F32(v) => json!({"ieee754":hex(&f64::from(*v).to_bits().to_be_bytes())}),
        Proto::F64(v) => json!({"ieee754":hex(&v.to_bits().to_be_bytes())}),
        Proto::String(v) => json!(v), Proto::Bytes(v) => json!({"hex":hex(v)}),
        Proto::Message(v) => projection(v),
        Proto::List(v) => Value::Array(v.iter().map(scalar).collect()),
        Proto::Map(_) => panic!("project protobuf map requires authored key projection"),
    }
}

pub(super) fn expected(id: &str, kind: &str, identity: &str, authority: &str,
    actor: i64, recipients: &[i64], value: Value, client: Value) -> Value {
    assert!(!authority.is_empty());
    let mut recipients = recipients.to_vec();
    recipients.sort_unstable();
    recipients.dedup();
    json!({"id":id,"kind":kind,"identity":identity,"authority":authority,
        "actor":actor,"recipients":recipients,"value":value,"client":client})
}

pub(super) struct Capture {
    name: String,
    consumer: &'static str,
    receipt_env: &'static str,
    scope: Value,
    directory: Option<PathBuf>,
    frozen: Vec<u8>,
    expected: Vec<Value>,
    records: Vec<Value>,
    ancillary: Vec<Value>,
    resolutions: BTreeMap<String, Value>,
    source_timestamps: BTreeMap<String,Value>,
    sequence: i64,
}
impl Capture {
    pub(super) fn freeze(name: &str, authority: &str, records: Vec<Value>) -> Self {
        assert!(!records.is_empty());
        let(exact,inventory)=match name{
            "office"=>("services::projects::tests::office::real_office_whole_batch_assets_roles_and_departure_capture","strict"),
            "lifecycle"=>("services::projects::tests::lifecycle::real_manual_funding_claims_history_and_deadlines_capture","strict"),
            "real-producers"=>("services::projects::tests::producers::real_fourteen_producers_exact_caps_sources_and_frozen_losses_capture","published-not-covered"),
            "freelance-queries"=>("services::projects::tests::freelance::queries_participation::real_freelance_queries_definitions_discovery_and_participation_capture","strict"),
            "freelance-sources"=>("services::projects::tests::freelance::sources_terminal::real_external_contribution_claim_acl_and_terminal_capture","strict"),
            "freelance-station"=>("services::projects::tests::freelance::station_delivery::real_station_escrow_partial_return_failure_and_restart_capture","strict"),
            _=>panic!("capture scope requires a fixed registered real exact"),
        };
        let freelance = name.starts_with("freelance-");
        let consumer = if freelance {"freelance-projects"} else {"corporation-projects"};
        let receipt_env = if freelance {"FREELANCE_PROJECTS_CAPTURE_RECEIPT"} else {"CORPORATION_PROJECTS_CAPTURE_RECEIPT"};
        let directory_env = if freelance {"FREELANCE_PROJECTS_CAPTURE_DIR"} else {"CORPORATION_PROJECTS_CAPTURE_DIR"};
        let scope=json!({"exact":exact,"on_item_change":inventory});
        let frozen = serde_json::to_vec(&json!({"schema":format!("{consumer}-expectations-v1"),
            "frozen_before_dispatch":true,"authority":authority,"records":records,"capture_scope":scope})).unwrap();
        let directory = std::env::var_os(directory_env).map(PathBuf::from);
        if let Some(directory) = &directory {
            use std::io::Write;
            let mut file = std::fs::OpenOptions::new().write(true).create_new(true)
                .open(directory.join(format!("{name}.frozen.json"))).unwrap();
            file.write_all(&frozen).unwrap();
        }
        eprintln!("corporation project expectations frozen case={name} sha256={}",
            infinity_core::hash::sha256_hex(&frozen));
        Self { name:name.into(), consumer, receipt_env, scope, directory, frozen, expected:records, records:Vec::new(),ancillary:Vec::new(),
            resolutions:BTreeMap::new(),source_timestamps:BTreeMap::new(),sequence:1 }
    }
    pub(super) fn sequence(&mut self)->i64 {
        self.sequence=self.sequence.checked_add(1).unwrap();self.sequence
    }
    pub(super) fn source_timestamp(&mut self,symbol:&str,entry:Value){
        assert!(self.source_timestamps.insert(symbol.into(),entry).is_none());
    }
    fn partial(&self,observation:Value){
        if let Some(directory)=&self.directory{
            use std::io::Write;
            let receipt:Value=serde_json::from_str(&std::env::var(self.receipt_env).expect("partial raw capture requires the actual child receipt")).unwrap();
            let entry=json!({"schema":format!("{}-partial-observation-v1",self.consumer),"final_union_verified":false,
                "capture_scope":self.scope,"receipt":receipt,"observation":observation});
            let mut file=std::fs::OpenOptions::new().create(true).append(true).open(directory.join(format!("{}.partial.jsonl",self.name))).unwrap();
            serde_json::to_writer(&mut file,&entry).unwrap();file.write_all(b"\n").unwrap();file.flush().unwrap();
        }
    }
    pub(super) fn received_frame(&self,recipient:i64,frame:&[u8]){
        self.partial(json!({"stage":"received-before-decode","transport":"gateway-notice-frame","recipients":[recipient],"raw_frame_hex":hex(frame),"raw_frame_size":frame.len(),"raw_frame_sha256":infinity_core::hash::sha256_hex(frame)}));
    }
    pub(super) fn ancillary_observation(&self,actor:i64,recipient:i64,event:&str,args:&[marshal::Value]){
        let payload=marshal::Value::Tuple(args.to_vec());
        let raw=marshal::dumps(&marshal::Value::tuple([marshal::Value::str(event),payload.clone()]));
        self.partial(json!({"stage":"received-published-notification","identity":event,"actor":actor,"recipients":[recipient],"frame_encoding":"published-notification-pair","raw_frame_hex":hex(&raw),"payload_hex":hex(&marshal::dumps(&payload))}));
    }
    pub(super) fn received_result(&self,id:&str,identity:&str,actor:i64,result:&Result<marshal::Value,infinity_service::call::CallError>){
        let observation=match result{
            Ok(value)=>json!({"stage":"received-before-assert","id":id,"identity":identity,"actor":actor,"kind":"marshal_response","payload_hex":hex(&marshal::dumps(value))}),
            Err(infinity_service::call::CallError::User{msg,dict})=>{
                let value=marshal::Value::tuple([marshal::Value::str(msg),marshal::Value::Dict(dict.iter().map(|(key,value)|(marshal::Value::str(key),value.clone())).collect())]);
                json!({"stage":"received-before-assert","id":id,"identity":identity,"actor":actor,"kind":"marshal_error","payload_hex":hex(&marshal::dumps(&value))})
            },
            Err(error)=>json!({"stage":"received-before-assert","id":id,"identity":identity,"actor":actor,"kind":"internal_error","diagnostic":format!("{error:?}"),"wire_payload_available":false}),
        };
        self.partial(observation);
    }
    pub(super) fn published_inventory(&self)->bool{self.scope["on_item_change"]=="published-not-covered"}
    fn strict_inventory(&mut self,actor:i64,recipient:i64,args:Vec<marshal::Value>){
        fn resolve(value:&mut Value,ids:&BTreeMap<String,Value>){
            if let Some(symbol)=value.get("$allocated").and_then(Value::as_str){
                *value=ids.get(symbol).expect("strict item identity must resolve before draining")["value"].clone();return;
            }
            match value{Value::Array(values)=>for value in values{resolve(value,ids);},Value::Object(values)=>for value in values.values_mut(){resolve(value,ids);},_=>{}}
        }
        fn scalar(value:&Value)->marshal::Value{
            match value{Value::Null=>marshal::Value::None,Value::Number(number)=>marshal::Value::Int(number.as_i64().unwrap()),_=>panic!("strict item row requires authored scalar")}
        }
        let actual=marshal::Value::Tuple(args);
        let id=self.expected.iter().filter(|row|row["kind"]=="marshal_notice"&&row["identity"]=="OnItemChange"
            &&row["actor"]==actor&&row["recipients"]==json!([recipient])
            &&!self.records.iter().any(|actual|actual["id"]==row["id"])).find_map(|row|{
                let mut value=row["value"].clone();resolve(&mut value,&self.resolutions);
                let fields=value[0]["rows"][0].as_array().expect("independent item DBRow oracle");
                let item=infinity_service::values::item_descriptor().row(&fields.iter().map(scalar).collect::<Vec<_>>());
                let actual_values=actual.items().unwrap();
                let valid_changes=match &actual_values[1]{marshal::Value::Dict(entries)=>{
                    let expected=value[1].as_object().unwrap();
                    entries.len()==expected.len()&&expected.iter().all(|(key,value)|entries.iter().any(|(actual_key,actual_value)|actual_key.as_int()==key.parse::<i64>().ok()&&*actual_value==scalar(value)))
                },_=>false};
                (actual_values[0]==item&&actual_values[2]==marshal::Value::None&&valid_changes).then(||row["id"].as_str().unwrap().to_owned())
            }).expect("unexpected strict OnItemChange payload or recipient");
        self.marshal(&id,"marshal_notice","OnItemChange",actor,&[recipient],&actual);
    }
    pub(super) fn ancillary(&mut self,actor:i64,recipient:i64,event:&str,args:Vec<marshal::Value>){
        self.ancillary_observation(actor,recipient,event,&args);
        if event=="OnItemChange"&&!self.published_inventory(){self.strict_inventory(actor,recipient,args);return;}
        assert!(!event.starts_with("eve_public.goal.")&&!event.starts_with("eve_public.corporationgoal.")&&!event.starts_with("eve_public.freelance."),"project notices cannot be hidden as ancillary");
        let payload=marshal::Value::Tuple(args);let bytes=marshal::dumps(&payload);
        let raw=marshal::dumps(&marshal::Value::tuple([marshal::Value::str(event),payload]));
        self.ancillary.push(json!({"id":format!("ancillary-{}",self.ancillary.len()),"kind":"marshal_notice","identity":event,"actor":actor,"recipients":[recipient],"frame_encoding":"published-notification-pair","consumer_status":"Not covered",
            "raw_frame_hex":hex(&raw),"raw_frame_size":raw.len(),"raw_frame_sha256":infinity_core::hash::sha256_hex(&raw),
            "payload_hex":hex(&bytes),"payload_size":bytes.len(),"payload_sha256":infinity_core::hash::sha256_hex(&bytes)}));
    }
    fn append(&mut self, id: &str, kind: &str, identity: &str, actor: i64,
        recipients: &[i64], bytes: &[u8]) -> usize {
        self.partial(json!({"stage":"ingested-record","id":id,"kind":kind,"identity":identity,"actor":actor,"recipients":recipients,"payload_hex":hex(bytes)}));
        assert!(!self.records.iter().any(|row| row["id"] == id), "duplicate actual capture ID {id}");
        assert!(recipients.windows(2).all(|pair| pair[0] < pair[1]));
        assert_eq!(kind.ends_with("notice"), !recipients.is_empty());
        let index = self.records.len();
        self.records.push(json!({"id":id,"kind":kind,"identity":identity,"actor":actor,
            "recipients":recipients,"payload_hex":hex(bytes)}));
        index
    }
    pub(super) fn request(&mut self, id: &str, actor: i64, request: &DynamicMessage) {
        self.append(id, "protobuf_request", request.descriptor().full_name(), actor, &[], &request.encode_to_vec());
    }
    pub(super) fn response(&mut self, id: &str, actor: i64, request: &DynamicMessage,
        response: &infinity_wire::protocol::Response) {
        self.partial(json!({"stage":"received-complete-response","id":id,"actor":actor,"request_identity":request.descriptor().full_name(),"request_hex":hex(&request.encode_to_vec()),"envelope_hex":hex(&response.encode_to_vec()),"status_code":response.status_code,"status_message":response.status_message}));
        let request_name = request.descriptor();
        let identity = format!("{}Response", request_name.full_name().strip_suffix("Request").unwrap());
        let payload = response.payload.as_ref().map_or(&[][..], |payload| payload.value.as_slice());
        let kind = if response.status_code == 200 { "protobuf_response" } else { "protobuf_error" };
        let index = self.append(id, kind, &identity, actor, &[], payload);
        self.records[index]["request_identity"] = json!(request_name.full_name());
        self.records[index]["request_hex"] = json!(hex(&request.encode_to_vec()));
        self.records[index]["envelope_hex"] = json!(hex(&response.encode_to_vec()));
    }
    /// Callers group only equal bytes delivered by actual registered transports.
    /// Include denied listeners when draining: unexpected delivery must fail the
    /// independently frozen exact recipient union rather than be filtered away.
    pub(super) fn notice(&mut self, id: &str, actor: i64, recipients: &[i64],
        notice: &infinity_wire::protocol::Notice) {
        self.partial(json!({"stage":"received-complete-notice","id":id,"actor":actor,"recipients":recipients,"envelope_hex":hex(&notice.encode_to_vec())}));
        let payload = notice.payload.as_ref().unwrap();
        let identity = payload.type_url.rsplit('/').next().unwrap();
        let index = self.append(id, "protobuf_notice", identity, actor, recipients, &payload.value);
        self.records[index]["envelope_hex"] = json!(hex(&notice.encode_to_vec()));
    }
    pub(super) fn marshal(&mut self, id: &str, kind: &str, identity: &str,
        actor: i64, recipients: &[i64], value: &marshal::Value) {
        self.append(id, kind, identity, actor, recipients, &marshal::dumps(value));
    }
    pub(super) fn marshal_request(&mut self, id: &str, identity: &str,
        actor: i64, args: &[marshal::Value], kwargs: &marshal::Value, bind: Option<&marshal::Value>) {
        let call = marshal::Value::tuple([marshal::Value::Tuple(args.to_vec()), kwargs.clone()]);
        let index = self.append(id, "marshal_request", identity, actor, &[], &marshal::dumps(&call));
        self.records[index]["binding"] = json!({"bound":bind.is_some(),
            "params_hex":hex(&marshal::dumps(bind.unwrap_or(&marshal::Value::None)))});
        self.partial(json!({"stage":"request-binding","id":id,"binding":self.records[index]["binding"]}));
    }
    pub(super) fn binding_response(&mut self, id: &str, request_id: &str, actor: i64,
        value: &marshal::Value, oid: &str, service: &str, params: &marshal::Value) {
        let index = self.append(id,"marshal_response","invbroker.GetInventoryFromId",actor,&[],&marshal::dumps(value));
        self.records[index]["request_id"] = json!(request_id);
        self.records[index]["callback_binding"] = json!({"oid":oid,"service":service,"params_hex":hex(&marshal::dumps(params))});
        self.partial(json!({"stage":"observed-callback-binding","id":id,"request_id":request_id,"callback_binding":self.records[index]["callback_binding"]}));
    }
    /// Evidence must come from a bounded durable lookup, not a returned UUID.
    pub(super) fn resolve(&mut self, symbol: &str, kind: &str, value: Value,
        authority: &str, selector: Value, bound: usize, rows: Vec<Value>) {
        assert!((1..=10_000).contains(&bound));
        assert_eq!(rows, vec![json!({"value":value})], "allocated identity lookup must be unique");
        let evidence = serde_json::to_vec(&json!({"selector":selector,"rows":rows})).unwrap();
        assert!(self.resolutions.insert(symbol.into(), json!({"kind":kind,"value":value,
            "authority":authority,"selector":selector,"bound":bound,"match_count":1,
            "evidence_hex":hex(&evidence),"evidence_size":evidence.len(),
            "evidence_sha256":infinity_core::hash::sha256_hex(&evidence)})).is_none());
    }
    pub(super) fn delivery_allocation(&mut self,symbol:&str,selector:&Value,value:i64,delivery:&str,rows:Vec<Value>){
        assert_eq!(self.consumer,"freelance-projects");assert_eq!(rows.len(),1);assert_eq!(rows[0]["value"],value);
        let evidence=serde_json::to_vec(&json!({"selector":selector,"query":selector["query"],"delivery_uuid":delivery,"rows":rows,"count":1})).unwrap();
        assert!(self.resolutions.insert(symbol.into(),json!({"kind":selector["kind"],"value":value,
            "authority":"frozen delivery-linked unique physical allocation","selector":selector,"bound":2,"match_count":1,
            "evidence_hex":hex(&evidence),"evidence_size":evidence.len(),"evidence_sha256":infinity_core::hash::sha256_hex(&evidence)})).is_none());
    }
    fn verify_union(&self){
        let actual: BTreeSet<_> = self.records.iter().map(|row| row["id"].as_str().unwrap()).collect();
        let expected: BTreeSet<_> = self.expected.iter().map(|row| row["id"].as_str().unwrap()).collect();
        assert_eq!(actual, expected, "full request/response/error/notice union");
        assert_eq!(actual.len(), self.records.len());
        for row in &self.records {
            let oracle = self.expected.iter().find(|oracle| oracle["id"] == row["id"]).unwrap();
            for key in ["kind", "identity", "actor", "recipients"] {
                assert_eq!(row[key], oracle[key], "{}: independent {key}", row["id"]);
            }
        }
    }
    pub(super) fn seed_handoff(mut self,outcome:Value)->Value{
        self.verify_union();
        let receipt=std::env::var(self.receipt_env).ok()
            .map(|text|serde_json::from_str::<Value>(&text).unwrap()).unwrap_or(Value::Null);
        for row in self.records.iter_mut().chain(&mut self.ancillary){row["receipt"]=receipt.clone();}
        json!({"schema":format!("{}-server-seed-evidence-v1",self.consumer),"process_role":"restart-liability-seed",
            "classification":"server-only/not-native-captured","native_outer_written":false,"captured_union_eligible":false,
            "actual_argv":std::env::args().collect::<Vec<_>>(),"receipt":receipt,
            "frozen_server_expectations":serde_json::from_slice::<Value>(&self.frozen).unwrap(),
            "frozen_template_hex":hex(&self.frozen),"frozen_template_size":self.frozen.len(),
            "frozen_template_sha256":infinity_core::hash::sha256_hex(&self.frozen),
            "records":self.records,"ancillary":self.ancillary,"resolutions":self.resolutions,"outcome":outcome})
    }
    pub(super) fn finish(mut self) {
        self.verify_union();
        if let Some(directory) = self.directory {
            let receipt: Value = serde_json::from_str(&std::env::var(self.receipt_env)
                .expect("Main supplies actual source, binary and run receipt")).unwrap();
            for field in ["base_sha", "head_sha", "wip_summary", "producer_command"] {
                assert!(!receipt["source"][field].as_str().unwrap().is_empty());
            }
            assert!(receipt["source"]["dirty"].is_boolean());
            let binary = receipt["binary"].as_str().unwrap();
            assert_eq!(binary.len(), 64);
            assert!(binary.bytes().all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)));
            let run = receipt["run"].as_str().unwrap();
            assert!(!run.is_empty());
            for row in &mut self.records { row["receipt"] = receipt.clone(); }
            for row in &mut self.ancillary { row["receipt"]=receipt.clone(); }
            let capture = json!({"schema":format!("{}-production-capture-v1",self.consumer),
                "fixture":"real-gameplay","run_id":run,"capture_scope":self.scope,"records":self.records,"ancillary":self.ancillary});
            let expectations = json!({"schema":format!("{}-expectations-v1",self.consumer),
                "records":self.expected,"capture_scope":self.scope,"frozen_template_hex":hex(&self.frozen),
                "frozen_template_size":self.frozen.len(),
                "frozen_template_sha256":infinity_core::hash::sha256_hex(&self.frozen),
                "resolutions":self.resolutions,"source_timestamps":self.source_timestamps});
            for (suffix, value) in [("capture", capture), ("expectations", expectations)] {
                let file = std::fs::OpenOptions::new().write(true).create_new(true)
                    .open(directory.join(format!("{}.{suffix}.json", self.name))).unwrap();
                serde_json::to_writer_pretty(file, &value).unwrap();
            }
        }
    }
}

/// Parent-side exit evidence for the non-native, liability-generating restart
/// seed. Its actual command/receipt and handoff digest survive temporary cleanup.
pub(super) fn seed_exit(command:&std::process::Command,status:&std::process::ExitStatus,manifest:&std::path::Path)->PathBuf{
    let freelance=command.get_envs().any(|(key,_)|key==std::ffi::OsStr::new("FREELANCE_PROJECTS_CAPTURE_RECEIPT"));
    let receipt_env=if freelance {"FREELANCE_PROJECTS_CAPTURE_RECEIPT"}else{"CORPORATION_PROJECTS_CAPTURE_RECEIPT"};
    let directory_env=if freelance {"FREELANCE_PROJECTS_CAPTURE_DIR"}else{"CORPORATION_PROJECTS_CAPTURE_DIR"};
    let parent=std::env::var(receipt_env).ok().map(|text|serde_json::from_str::<Value>(&text).unwrap()).unwrap_or(Value::Null);
    let child=command.get_envs().find(|(key,_)|*key==std::ffi::OsStr::new(receipt_env))
        .and_then(|(_,value)|value).map(|text|serde_json::from_str::<Value>(text.to_str().unwrap()).unwrap()).unwrap_or(Value::Null);
    let argv=std::iter::once(command.get_program()).chain(command.get_args()).map(|arg|arg.to_str().unwrap().to_owned()).collect::<Vec<_>>();
    let bytes=manifest.exists().then(||std::fs::read(manifest).unwrap());if status.success(){assert!(bytes.is_some(),"a successful seed must persist its complete server evidence");}
    let handoff=bytes.map(|bytes|json!({"file":"fixture.json","size":bytes.len(),"sha256":infinity_core::hash::sha256_hex(&bytes)}));
    let evidence=json!({"schema":if freelance {"freelance-projects-restart-seed-exit-v1"}else{"corporation-projects-restart-seed-exit-v1"},"process_role":"parent-orchestrator","receipt":parent,
        "actual_parent_argv":std::env::args().collect::<Vec<_>>(),"seed_actual_command_argv":argv,"seed_receipt":child,
        "seed_role":"server-only/not-native-captured","exit":{"success":status.success(),"code":status.code(),"display":status.to_string()},"handoff":handoff});
    let path=manifest.with_file_name("restart-seed.exit.json");
    let archive=std::env::var_os(directory_env).map(PathBuf::from).map(|directory|directory.join("restart-seed.exit.json"));
    for target in std::iter::once(&path).chain(archive.as_ref()){
        let file=std::fs::OpenOptions::new().write(true).create_new(true).open(target).unwrap();serde_json::to_writer_pretty(file,&evidence).unwrap();
    }
    path
}
