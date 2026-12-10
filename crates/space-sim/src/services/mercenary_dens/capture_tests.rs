//! Real producer receipts for the mercenary-den original-consumer probe.
//! Payloads come only from completed gameplay gateway calls and delivered events.
//! Expectations are supplied from committed DAO projections, never protobuf decode.
use prost::Message;
use prost_reflect::{DynamicMessage, ReflectMessage};
use serde_json::{json, Value};
use crate::services::mercenary_dens::model::Projection;

pub(super) struct Capture { records: Vec<Value>, receipt: Value, prefix:&'static str }
fn hex(bytes: &[u8]) -> String { bytes.iter().map(|b|format!("{b:02x}")).collect() }
impl Capture {
    pub(super) fn new() -> Self {
        use std::io::Read;
        use sha2::Digest;
        let mut file=std::fs::File::open(std::env::current_exe().unwrap()).unwrap();
        let mut digest=sha2::Sha256::new();
        let mut buffer=[0u8;16*1024];
        loop {let count=file.read(&mut buffer).unwrap();if count==0 {break;}digest.update(&buffer[..count]);}
        let binary=hex(&digest.finalize());
        let source = std::env::var("INFINITY_DEN_CAPTURE_SOURCE").expect("source receipt");
        let run = std::env::var("INFINITY_DEN_CAPTURE_RUN").expect("run receipt");
        assert!(!source.is_empty() && !run.is_empty());
        Self { records: Vec::new(), receipt: json!({"source":source,"binary":binary,"run":run}), prefix:"" }
    }
    pub(super) fn phase(prefix:&'static str)->Self {let mut capture=Self::new();capture.prefix=prefix;capture}
    pub(super) async fn response(&mut self, gateway: &crate::gateway::Gateway,
        request: DynamicMessage, user: i64, character: i64, id: &str, status: u32,
        expected: Value) {
        let response = crate::gateway::mercenary_dens::tests::send(gateway,&request,user,character).await;
        assert_eq!(response.status_code,status,"{id}: {}",response.status_message);
        self.record_response(&request,&response,id,status,expected);
    }
    pub(super) fn record_response(&mut self,request:&DynamicMessage,response:&infinity_wire::protocol::Response,
        id:&str,status:u32,expected:Value) {
        assert_eq!(response.status_code,status,"{id}: {}",response.status_message);
        let payload=response.payload.as_ref().expect("den failures carry the actual typed response");
        self.records.push(json!({"id":format!("{}{id}",self.prefix),"kind":"protobuf_response",
            "identity":crate::gateway::mercenary_dens::tests::type_name(&payload.type_url),"status":status,
            "request_identity":request.descriptor().full_name(),"request_hex":hex(&request.encode_to_vec()),
            "envelope_hex":hex(&response.encode_to_vec()),"payload_hex":hex(&payload.value),
            "expected":expected,"receipt":self.receipt}));
    }
    pub(super) fn notice(&mut self, id: &str, notice: &DynamicMessage, expected: Value) {
        self.records.push(json!({"id":format!("{}{id}",self.prefix),"kind":"protobuf_notice","identity":notice.descriptor().full_name(),
            "status":null,"payload_hex":hex(&notice.encode_to_vec()),"expected":expected,"receipt":self.receipt}));
    }
    pub(super) fn event(&mut self, id: &str, identity: &str, args: &[marshal::Value], expected: Value) {
        self.records.push(json!({"id":format!("{}{id}",self.prefix),"kind":"marshal_event","identity":identity,"status":null,
            "payload_hex":hex(&marshal::dumps(&marshal::Value::Tuple(args.to_vec()))),
            "expected":expected,"receipt":self.receipt}));
    }
    pub(super) fn rpc(&mut self,id:&str,value:&marshal::Value,expected:Value) {
        self.records.push(json!({"id":format!("{}{id}",self.prefix),"kind":"marshal_event",
            "identity":"CallComponentFromClient.ExtractInfomorphsToShip","status":null,
            "payload_hex":hex(&marshal::dumps(value)),"expected":expected,"receipt":self.receipt}));
    }
    pub(super) fn save(self) {
        let output = std::env::var_os("INFINITY_DEN_CAPTURE_OUTPUT").expect("capture output");
        assert!(!self.records.is_empty());
        let mut ids = std::collections::BTreeSet::new();
        for record in &self.records { assert!(ids.insert(record["id"].as_str().unwrap())); }
        let report = json!({"schema":"mercenary-den-economy-production-capture-v1",
            "fixture":"real-gameplay","records":self.records});
        std::fs::write(output,serde_json::to_vec_pretty(&report).unwrap()).unwrap();
    }
}
fn consumer_time(at:i64)->i64 {
    // Original timestamp_to_blue uses Timestamp.ToSeconds, not its nanos.
    at-at.rem_euclid(infinity_core::consts::FILETIME_SECOND)
}
pub(super) fn simulation(p: &Projection) -> Value {
    let r = &p.row;
    let paused=r.evolution_paused_at.map(consumer_time);
    json!({"development_level":r.development,"development_stage":stage(p,r.development),
        "anarchy_level":r.anarchy,"anarchy_stage":stage(p,r.anarchy),"is_paused":paused.is_some(),
        "development_last_paused_at":paused,"anarchy_last_paused_at":paused,
        "development_last_simulated_at":if paused.is_none(){Some(consumer_time(r.development_at-r.development_remainder))}else{None},
        "anarchy_last_simulated_at":if paused.is_none(){Some(consumer_time(r.anarchy_at-r.anarchy_remainder))}else{None}})
}
fn stage(p: &Projection, level: i64) -> usize {
    p.definitions.stages.iter().position(|s|(s.minimum..=s.maximum).contains(&level)).unwrap()+1
}
pub(super) fn evolution_definition(p: &Projection) -> Value {
    let bands: serde_json::Map<String,Value> = p.definitions.stages.iter().enumerate()
        .map(|(i,s)|((i+1).to_string(),json!([s.minimum,s.maximum]))).collect();
    let workforce: serde_json::Map<String,Value> = p.definitions.stages.iter().enumerate()
        .map(|(i,s)|((i+1).to_string(),json!(p.workforce_basis*s.workforce_percent/100))).collect();
    json!({"development_unit_increase_time_seconds":p.definitions.evolution_seconds,
        "development_level_bands_by_stage":bands,"anarchy_unit_increase_time_seconds":p.definitions.evolution_seconds,
        "anarchy_level_bands_by_stage":bands,"anarchy_workforce_consumption_by_stage":workforce})
}
pub(super) fn infomorph_definition(p: &Projection) -> Value {
    let rates: serde_json::Map<String,Value> = p.definitions.stages.iter().enumerate()
        .map(|(i,s)|((i+1).to_string(),json!([s.yield_min,s.yield_max]))).collect();
    json!({"type_id":p.definitions.infomorph_type,"capacity":p.definitions.capacity,
        "generation_rate_tick_seconds":p.definitions.production_seconds,"generation_rates":rates})
}
pub(super) fn owner(p: &Projection) -> Value {
    let mut infomorphs = infomorph_definition(p);
    infomorphs["count"] = json!(p.row.infomorphs);
    infomorphs["last_generation_tick"] = json!(consumer_time(p.row.production_at-p.row.production_remainder));
    json!({"item_id":p.row.item_id,"type_id":p.row.type_id,"owner_id":p.row.owner_id,
        "skyhook_id":p.row.skyhook_id,"solar_system_id":p.row.system_id,"planet_id":p.row.planet_id,
        "is_enabled":p.row.enabled,"is_cargo_extraction_enabled":p.cargo_extraction_enabled,
        "skyhook_owner_id":p.skyhook_owner,
        "evolution":{"definition":evolution_definition(p),"simulation":simulation(p)},"infomorphs":infomorphs})
}
