//! Pre-action GM moderation oracles and real root-dispatch wire capture.
//! Mirrors the chat and mail client scalar RPCs and GM poke notification.
//! Fixtures supply identities and expected outcomes before any RPC; production
//! dispatch and socket bytes supply observations. No synthetic notifications.
use crate::client::Client;
use infinity_core::hash::{hex_bytes, sha256_hex};
use infinity_service::call::{Call, CallError, CallResult};
use marshal::Value;
use serde_json::{json, Value as Json};
use sha2::{Digest, Sha256};
use std::{io::{Read, Write}, path::PathBuf};

pub(crate) fn argument(value: &Value) -> Json {
    match value {
        Value::None => Json::Null,
        Value::Int(value) => json!(value),
        Value::Bytes(value) => json!(std::str::from_utf8(value).unwrap()),
        Value::Unicode(value) => json!(value),
        Value::Tuple(values) | Value::List(values) => values.iter().map(argument).collect(),
        Value::Dict(values) => Json::Object(values.iter().map(|(key, value)|
            (key.as_text().unwrap().into_owned(), argument(value))).collect()),
        other => panic!("unsupported capture argument {other:?}"),
    }
}

pub(crate) fn session(client: &Client) -> Json {
    json!({"charid": client.session.int("charid"), "userid": client.session.int("userid"),
        "corpid": client.session.int("corpid"), "allianceid": client.session.int("allianceid"),
        "solarsystemid2": client.session.int("solarsystemid2"),
        "sessionid": client.session.sid, "login_role": client.login.role})
}

pub(crate) struct Capture {
    output: Option<PathBuf>,
    scenario: String,
    run_id: String,
    receipt: Json,
    frozen_hash: String,
    expectations: Vec<Json>,
    records: Vec<Json>,
}

impl Capture {
    pub(crate) fn new(scenario: &str, expectations: Vec<Json>) -> Self {
        let output = std::env::var_os("CHAT_GM_CAPTURE_DIR").map(PathBuf::from);
        let mut run_id = String::new();
        let mut receipt = Json::Null;
        let document;
        let mut frozen_hash = String::new();
        if let Some(directory) = &output {
            run_id = std::env::var("CHAT_GM_RUN_ID").expect("capture run id required");
            assert!(!run_id.is_empty());
            let argv: Vec<_> = std::env::args().collect();
            let source: Json = serde_json::from_str(&std::env::var("CHAT_GM_SOURCE_BINDING")
                .expect("source binding required")).unwrap();
            for field in ["base_sha", "head_sha", "dirty_diff_sha256"] {
                assert!(!source[field].as_str().expect("source identity required").is_empty());
            }
            assert_eq!(source["producer_argv"], json!(argv));
            let mut binary = std::fs::File::open(std::env::current_exe().unwrap()).unwrap();
            let mut hash = Sha256::new();
            let mut buffer = [0; 16384];
            loop {
                let count = binary.read(&mut buffer).unwrap();
                if count == 0 { break; }
                hash.update(&buffer[..count]);
            }
            receipt = json!({"run_id":run_id,"source":source,"argv":argv,"binary":hex_bytes(&hash.finalize())});
            document = serde_json::to_vec_pretty(&json!({
                "schema":"chat-gm-moderation-expectations-v1", "scenario":scenario,
                "run_id":run_id, "records":expectations,
            })).unwrap();
            frozen_hash = sha256_hex(&document);
            let mut file = std::fs::OpenOptions::new().write(true).create_new(true)
                .open(directory.join(format!("{scenario}.expectations.json"))).unwrap();
            file.write_all(&document).unwrap();
            file.sync_all().unwrap();
            println!("CHAT_GM_FREEZE {scenario} {run_id} {frozen_hash}");
        }
        Self { output, scenario:scenario.into(), run_id, receipt, frozen_hash, expectations, records:Vec::new() }
    }

    pub(crate) async fn dispatch(&mut self, client: &mut Client, id: &str,
        service: &str, method: &str, args: Vec<Value>) -> CallResult {
        let expected = &self.expectations[self.records.len()];
        let kwargs = Value::Dict(vec![]);
        let request = marshal::dumps(&Value::tuple([Value::Tuple(args.clone()), kwargs.clone()]));
        assert_eq!(expected["id"], id);
        assert_eq!(expected["service"], service);
        assert_eq!(expected["method"], method);
        assert_eq!(expected["args"], argument(&Value::Tuple(args.clone())));
        assert_eq!(expected["kwargs"], argument(&kwargs));
        assert_eq!(expected["session"], session(client));
        let result = crate::services::dispatch(client, &Call {
            request:None, service, method, args:&args, kwargs:&kwargs, bound:false, bind_params:None,
        }).await;
        let (wire, error) = match &result {
            Ok(value) => (marshal::dumps(value), Json::Null),
            Err(CallError::User { msg, dict }) => (
                marshal::dumps(&infinity_service::values::user_error(msg, dict.clone())),
                json!({"kind":"UserError","message":msg,"params":Json::Object(dict.iter()
                    .map(|(key,value)| (key.clone(),argument(value))).collect())})),
            Err(error) => panic!("unexpected internal error {error:?}"),
        };
        self.records.push(json!({"id":id,"service":service,"method":method,
            "args":argument(&Value::Tuple(args)),"kwargs":{},"session":session(client),
            "error":error,"receipt":self.receipt,"notifications":[],
            "request_hex":hex_bytes(&request),"request_size":request.len(),"request_sha256":sha256_hex(&request),
            "marshal_hex":hex_bytes(&wire),"marshal_size":wire.len(),"marshal_sha256":sha256_hex(&wire)}));
        self.save();
        assert_eq!(error, expected["error"], "{id}");
        if let Ok(value) = &result { assert_eq!(*value, Value::None, "{id}"); }
        result
    }

    /// Accept only a raw frame read from the genuine recipient transport.
    pub(crate) fn notification(&mut self, id: &str, recipient: i64, receiver: Json, bytes: &[u8]) {
        use infinity_wire::macho::{Address, Packet, cmd};
        let packet = Packet::from_value(&marshal::loads(bytes).unwrap()).unwrap();
        assert_eq!(packet.command, cmd::NOTIFICATION);
        assert_eq!(argument(&packet.user_id), receiver["userid"]);
        let Address::Broadcast { broadcast_id, narrowcast, idtype } = &packet.destination else { panic!("broadcast notification required") };
        let event = broadcast_id.as_text().unwrap();
        assert_eq!(event, "OnCharacterPokedByGM");
        let envelope = packet.body[0].items().unwrap();
        let payload = envelope[1].as_bytes().unwrap();
        let decoded = marshal::loads(payload).unwrap();
        let decoded = decoded.items().unwrap();
        assert_eq!(decoded[0], Value::Int(1));
        let notification = json!({"recipient":recipient,"event":event,"args":argument(&decoded[1]),
            "receiver_session":receiver,"destination":{"kind":"broadcast","event":event,
                "narrowcast":argument(narrowcast),"idtype":argument(idtype)},
            "marshal_hex":hex_bytes(payload),"marshal_size":payload.len(),"marshal_sha256":sha256_hex(payload),
            "packet_hex":hex_bytes(bytes),"packet_size":bytes.len(),"packet_sha256":sha256_hex(bytes)});
        let index = self.records.iter().position(|r| r["id"] == id).unwrap();
        for field in ["recipient","event","args","receiver_session","destination"] {
            assert_eq!(notification[field], self.expectations[index]["notifications"][0][field]);
        }
        self.records[index]["notifications"] = json!([notification]);
        self.save();
    }

    fn save(&self) {
        let Some(output) = &self.output else { return };
        let path = output.join(format!("{}.capture.json", self.scenario));
        let partial = path.with_extension("partial");
        let file = std::fs::File::create(&partial).unwrap();
        serde_json::to_writer_pretty(&file, &json!({"schema":"chat-gm-moderation-production-capture-v1",
            "fixture":"real-gameplay","scenario":self.scenario,"run_id":self.run_id,
            "expectations_sha256":self.frozen_hash,"records":self.records})).unwrap();
        file.sync_all().unwrap();
        std::fs::rename(partial, path).unwrap();
    }

    pub(crate) fn finish(self) {
        assert_eq!(self.records.len(), self.expectations.len());
        for (actual, expected) in self.records.iter().zip(&self.expectations) {
            assert_eq!(actual["notifications"].as_array().unwrap().len(), expected["notifications"].as_array().unwrap().len());
        }
        self.save();
    }
}
