//! Real gateway request capture used by the workforce player-flow consumer.
//! This helper records only server-produced bytes; it does not synthesize notices.
use prost::Message;
use prost_reflect::{DynamicMessage, ReflectMessage};
use serde_json::{json, Value};
use crate::gateway::{self, message};
pub(crate) struct Capture { pub requests: Vec<Value>, pub notices: Vec<Value> }
fn hex(bytes: &[u8]) -> String { bytes.iter().map(|byte| format!("{byte:02x}")).collect() }
impl Capture {
    pub(crate) fn new() -> Self { Self { requests: Vec::new(), notices: Vec::new() } }
    pub(crate) async fn send(&mut self, gateway: &gateway::Gateway, request: DynamicMessage, user: i64, character: i64, stage: &str, hub: i64, status: u32) -> Option<DynamicMessage> {
        let name = request.descriptor().full_name().to_owned();
        let response = gateway::sov_resources::tests::send(gateway, &request, user, character).await;
        assert_eq!(response.status_code, status, "{stage} {name}: {}", response.status_message);
        self.requests.push(json!({"stage":stage,"hub":hub,"name":name,"request_hex":hex(&request.encode_to_vec()),"response_hex":hex(response.payload.as_ref().map(|payload|payload.value.as_slice()).unwrap_or_default()),"status":response.status_code}));
        response.payload.map(|payload| DynamicMessage::decode(message::response_for(&name).unwrap().descriptor(), payload.value.as_slice()).unwrap())
    }
    pub(crate) fn drain(&mut self, stream: &mut gateway::notices::registry::Registration, stage: &str) {
        while let Ok(frame) = stream.rx.try_recv() {
            let (_, notice) = gateway::tests::decode_notice(&frame);
            let name = notice.descriptor().full_name().to_owned();
            if name == super::wire::CONFIGURED || name == super::wire::STATE_CHANGED {
                let hub = super::wire::id(&notice,"hub").unwrap();
                self.notices.push(json!({"stage":stage,"hub":hub,"name":name,"payload_hex":hex(&notice.encode_to_vec())}));
            }
        }
    }
    pub(crate) fn save(&self, hubs: &[(i64,i64)]) {
        if let Some(path) = std::env::var_os("INFINITY_WORKFORCE_PROBE") {
            let binary = std::fs::read(std::env::current_exe().unwrap()).unwrap();
            let value = json!({"schema":1,"binary_sha256":infinity_core::hash::sha256_hex(&binary),"source_sha256":{
                "wire":infinity_core::hash::sha256_hex(include_bytes!("wire.rs")),
                "engine":infinity_core::hash::sha256_hex(include_bytes!("../../services/workforce/network.rs"))},
                "requests":self.requests,"notices":self.notices,"hubs":hubs.iter().map(|(hub,system)|json!({"hub":hub,"system":system})).collect::<Vec<_>>()});
            std::fs::write(path,serde_json::to_vec_pretty(&value).unwrap()).unwrap();
        }
    }
}
