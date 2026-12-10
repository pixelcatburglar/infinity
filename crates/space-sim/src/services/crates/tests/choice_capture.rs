//! Optional raw marshal evidence for real crate dispatch and committed notifications.
//! Expectations are frozen before dispatch; only item IDs resolve from durable receipts.
//! The private packet decoder is local because the existing ship-test decoder is private.
use super::choice_fixture::*;
use super::*;
use serde_json::{json, Value as Json};
use std::{collections::BTreeMap, io::Write, path::PathBuf};

pub(super) struct Capture {
    name: String,
    directory: Option<PathBuf>,
    frozen: Vec<u8>,
    expected: Vec<Json>,
    records: Vec<Json>,
    resolutions: BTreeMap<String, Json>,
    order: Vec<Json>,
}
fn hex(bytes: &[u8]) -> String { bytes.iter().map(|b| format!("{b:02x}")).collect() }
pub(super) fn expected(id: &str, kind: &str, service: &str, method: &str, value: Json) -> Json {
    json!({"id":id,"kind":kind,"service":service,"method":method,"value":value,"authority":"native crate catalogue and client crate controller; explicit fixture identities"})
}
pub(super) fn item(id: Json, ty: i32, owner: i64, location: i64, quantity: i64) -> Json {
    json!({"itemID":id,"typeID":ty,"ownerID":owner,"locationID":location,"flagID":infinity_core::consts::FLAG_HANGAR,"quantity":quantity,"stacksize":quantity,"singleton":0})
}
impl Capture {
    pub fn freeze(name: &str, records: Vec<Json>) -> Self {
        let frozen = serde_json::to_vec(&json!({"schema":"crate-choice-rewards-expectations-v1","records":records})).unwrap();
        let directory = std::env::var_os("CRATE_CHOICE_CAPTURE_DIR").map(PathBuf::from);
        if let Some(directory) = &directory {
            let mut file = std::fs::OpenOptions::new().write(true).create_new(true).open(directory.join(format!("{name}.frozen.json"))).unwrap();
            file.write_all(&frozen).unwrap();
        }
        let now=infinity_core::time::filetime_now();
        eprintln!("crate choice FREEZE case={name} filetime={now} sha256={} records={}",infinity_core::hash::sha256_hex(&frozen),records.len());
        Self { name: name.into(), directory, frozen, expected: records, records: Vec::new(), resolutions: BTreeMap::new(), order:vec![json!({"action":"freeze","filetime":now})] }
    }
    pub fn record(&mut self, id: &str, kind: &str, service: &str, method: &str, value: &Value) {
        let now=infinity_core::time::filetime_now();
        eprintln!("crate choice RECORD case={} id={id} kind={kind} filetime={now} ordinal={}",self.name,self.order.len());
        self.order.push(json!({"action":kind,"id":id,"filetime":now}));
        self.records.push(json!({"id":id,"kind":kind,"service":service,"method":method,"marshal_hex":hex(&marshal::dumps(value))}));
    }
    pub async fn call(&mut self, id: &str, f: &mut Scene, service: &str, method: &str, args: &[Value], bind: Option<&Value>, key: Option<infinity_service::call::RequestKey>) -> CallResult {
        self.record(&format!("{id}.request"), "request", service, method, &Value::tuple([Value::Tuple(args.to_vec()), Value::Dict(vec![])]));
        f.clear_notifications();
        let result = invoke(&mut f.client, service, method, args, bind, key).await;
        match &result {
            Ok(value) => self.record(&format!("{id}.response"), "response", service, method, value),
            Err(CallError::User { msg, dict }) => self.record(&format!("{id}.error"), "error", service, method, &Value::tuple([Value::str(msg), Value::Dict(dict.iter().map(|(k,v)| (Value::str(k),v.clone())).collect())])),
            Err(error) => panic!("actual internal refusal: {error:?}"),
        }
        for (index, (name, args)) in f.notifications().into_iter().enumerate() {
            self.record(&format!("{id}.notification.{index}"), "notification", service, &name, &Value::Tuple(args));
        }
        result
    }
    pub fn resolve(&mut self, symbol: &str, id: i64, key: infinity_service::call::RequestKey, evidence: Json) {
        let now=infinity_core::time::filetime_now();
        self.order.push(json!({"action":"independent-durable-resolution","symbol":symbol,"filetime":now,"evidence":evidence}));
        eprintln!("crate choice RESOLVE case={} symbol={symbol} filetime={now} id={id} evidence={evidence}",self.name);
        self.resolutions.insert(symbol.into(), json!({"value":id,"authority":format!("game.crate_openings session={} call={} joined game.items: {evidence}",key.session_id,key.call_id)}));
    }
    pub fn finish(mut self) {
        let actual: std::collections::BTreeSet<_> = self.records.iter().map(|r| r["id"].as_str().unwrap()).collect();
        let expected: std::collections::BTreeSet<_> = self.expected.iter().map(|r| r["id"].as_str().unwrap()).collect();
        assert_eq!(actual, expected, "capture and expectation exact ID union");
        assert_eq!(actual.len(), self.records.len(), "unique evidence row IDs");
        if let Some(directory) = self.directory {
            let receipt: Json = serde_json::from_str(&std::env::var("CRATE_CHOICE_CAPTURE_RECEIPT").expect("Main supplies actual source/binary/run receipt JSON")).unwrap();
            for field in ["base_sha", "head_sha", "wip_summary", "producer_command"] { assert!(!receipt["source"][field].as_str().unwrap().is_empty()); }
            assert!(receipt["source"]["dirty"].is_boolean());
            assert!(!receipt["binary"].as_str().unwrap().is_empty());
            assert!(!receipt["run"].as_str().unwrap().is_empty());
            for record in &mut self.records { record["receipt"] = receipt.clone(); }
            let run_id = std::env::var("CRATE_CHOICE_CAPTURE_RUN_ID").expect("actual run identity");
            let capture = json!({"schema":"crate-choice-rewards-production-capture-v1","fixture":"real-gameplay","run_id":run_id,"records":self.records});
            let expectations = json!({"schema":"crate-choice-rewards-expectations-v1","records":self.expected,"frozen_template_hex":hex(&self.frozen),"frozen_template_size":self.frozen.len(),"frozen_template_sha256":infinity_core::hash::sha256_hex(&self.frozen),"resolutions":self.resolutions});
            for (suffix, value) in [("capture", capture), ("expectations", expectations), ("order",json!({"case":self.name,"events":self.order}))] {
                let file = std::fs::OpenOptions::new().write(true).create_new(true).open(directory.join(format!("{}.{suffix}.json",self.name))).unwrap();
                serde_json::to_writer_pretty(file,&value).unwrap();
            }
        }
    }
}
pub(super) fn notifications(client: &crate::client::Client) -> Vec<(String, Vec<Value>)> {
    client.outbox.iter().filter_map(|packet| {
        let infinity_wire::macho::Address::Broadcast { broadcast_id, .. } = &packet.destination else { return None };
        let name = broadcast_id.as_text()?.into_owned();
        let envelope = packet.body.first()?.items()?;
        let payload = marshal::loads(envelope.get(1)?.as_bytes()?).unwrap();
        let fields = payload.items().unwrap();
        assert_eq!(fields[0].as_int(),Some(1));
        Some((name, fields[1].items().unwrap().to_vec()))
    }).collect()
}
/// Pre-dispatch complete success contract, including the two real item notices.
pub(super) fn opening(name: &str, source: i64, source_type: i32, source_count: i64, ty: i32, count: i64, binding: bool, f: &Scene) -> Capture {
    use infinity_core::consts::{IX_LOCATION_ID, IX_FLAG, IX_STACK_SIZE, LOCATION_JUNKYARD, FLAG_HANGAR};
    let symbol = format!("{name}.reward");
    let allocated = json!({"$allocated":symbol});
    let mut records = vec![
        expected(&format!("{name}.request"),"request","crateService","CustomOpenCrate",json!([[source,ty],{}])),
        expected(&format!("{name}.response"),"response","crateService","CustomOpenCrate",json!([[allocated,ty,count]])),
    ];
    let source_location = if source_count == 1 { LOCATION_JUNKYARD } else { f.station };
    let source_quantity = if source_count == 1 { source_count } else { source_count - 1 };
    let mut old = serde_json::Map::new();
    old.insert(if source_count == 1 { IX_LOCATION_ID } else { IX_STACK_SIZE }.to_string(),json!(if source_count == 1 { f.station } else { source_count }));
    records.push(expected(&format!("{name}.notification.0"),"notification","crateService","OnItemChange",json!([item(json!(source),source_type,f.actor.character,source_location,source_quantity),old,null])));
    if binding {
        records.push(expected(&format!("{name}.notification.2"),"notification","crateService","OnSoulBoundChanged",json!([{"itemID":allocated,"bound":1,"ownerID":f.actor.character}])));
    }
    let old = [(IX_LOCATION_ID.to_string(),json!(f.station)),(IX_FLAG.to_string(),json!(FLAG_HANGAR)),(IX_STACK_SIZE.to_string(),json!(count))].into_iter().collect::<serde_json::Map<_,_>>();
    records.push(expected(&format!("{name}.notification.1"),"notification","crateService","OnItemChange",json!([item(allocated,ty,f.actor.character,f.station,count),old,null])));
    Capture::freeze(name,records)
}
