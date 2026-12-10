//! Real project consumers and independent original-wire capture subsets.
//! Tests use actual gameplay, service dispatch, authored policy and persisted
//! rights; no synthetic progress or manufactured completion events are admitted.
mod capture;
mod expectations;
mod fixture;
mod freelance;
mod lifecycle;
mod office;
mod scheduling;
mod gameplay;
mod producers;
mod source_capture;
mod race;
mod governance;
pub(crate) use scheduling::after_lethal_capture;
pub(super) use scheduling::after_terminal_prepare;

use std::collections::BTreeMap;
use prost::Message;
use prost_reflect::{DynamicMessage, ReflectMessage, Value as P};
use serde_json::{json, Value};
use capture::{Capture, expected, projection, hex};
use expectations::*;
use fixture::Scene;

struct Notice {
    id: String,
    message: DynamicMessage,
    actor: i64,
    recipients: Vec<i64>,
    client: Value,
}
struct Operation {
    id: String,
    request: DynamicMessage,
    pilot: usize,
    at: i64,
    status: u32,
    status_message: String,
    allocation: Option<([u8;16], [u8;16], bool)>,
    response: Option<DynamicMessage>,
    client: Value,
    notices: Vec<Notice>,
}
impl Operation {
    fn records(&self, scene: &Scene) -> Vec<Value> {
        let identity = self.request.descriptor();
        let actor = scene.actor(self.pilot);
        let mut rows = vec![expected(&format!("{}.request",self.id),"protobuf_request",identity.full_name(),
            &self.id,actor,&[],projection(&self.request),json!({})),
            expected(&format!("{}.response",self.id),if self.status == 200 {"protobuf_response"} else {"protobuf_error"},
                response(&self.request).descriptor().full_name(),&self.id,actor,&[],
                reply_value(&self.request,self.status,&self.status_message,self.response.as_ref()),self.client.clone())];
        rows.extend(self.notices.iter().map(|notice| expected(&notice.id,"protobuf_notice",notice.message.descriptor().full_name(),
            &self.id,notice.actor,&notice.recipients,projection(&notice.message),json!({"result":notice.client}))));
        rows
    }
}
fn replace_ids(message: &mut DynamicMessage, ids: &BTreeMap<Vec<u8>, Vec<u8>>) {
    fn replace(value: &mut P, ids: &BTreeMap<Vec<u8>,Vec<u8>>) {
        match value {
            P::Bytes(bytes) => if let Some(id) = ids.get(bytes.as_ref()) { *bytes = id.clone().into(); },
            P::Message(message) => replace_ids(message,ids),
            P::List(values) => for value in values { replace(value,ids); },
            _ => (),
        }
    }
    let fields: Vec<_> = message.fields().map(|(field,value)| (field,value.clone())).collect();
    for (field, mut value) in fields { replace(&mut value,ids); message.set_field(&field,value); }
}
async fn send(scene: &mut Scene, capture: &mut Capture, operation: &Operation, ids: &mut BTreeMap<Vec<u8>,Vec<u8>>) {
    let mut request = operation.request.clone();
    replace_ids(&mut request,ids);
    let pilot = &scene.pilots[operation.pilot];
    capture.request(&format!("{}.request",operation.id),pilot.ids.character,&request);
    let reply = crate::gateway::corporation_projects::tests::send_at(&scene.gateway,&request,pilot.ids.account,
        pilot.ids.character,pilot.application,operation.at).await;
    capture.response(&format!("{}.response",operation.id),pilot.ids.character,&request,&reply);
    assert_eq!(reply.status_code,operation.status,"{}: {}",operation.id,reply.status_message);
    if let Some((goal,asset,paid)) = operation.allocation {
        let name = request.get_field_by_name("name").unwrap().as_str().unwrap().to_owned();
        let asset_symbol = format!("{}.asset",operation.id);
        let freelance = request.descriptor().full_name().starts_with("eve_public.freelance.");
        let kind = if freelance {"project_uuid"} else {"goal_uuid"};
        let symbol = format!("{}.{}",operation.id,if freelance {"project"} else {"goal"});
        resolve_goal(scene,capture,&name,&symbol,paid.then_some(asset_symbol.as_str()),
            goal,asset,ids,kind).await;
    }
    assert_eq!(reply.status_message,operation.status_message,"{}",operation.id);
    match (&operation.response,&reply.payload) {
        (None,None) => (),
        (Some(expected),Some(actual)) => {
            let mut expected = expected.clone(); replace_ids(&mut expected,ids);
            let expected = DynamicMessage::decode(expected.descriptor(),expected.encode_to_vec().as_slice()).unwrap();
            assert_eq!(actual.type_url.rsplit('/').next().unwrap(),expected.descriptor().full_name());
            let actual = DynamicMessage::decode(expected.descriptor(),actual.value.as_slice()).unwrap();
            assert_eq!(actual,expected,"{}: independent complete response",operation.id);
        }
        pair => panic!("{}: response payload presence mismatch: {pair:?}",operation.id),
    }
    drain(scene,capture,&operation.notices,ids);
    drain_ancillary(scene,capture,operation.pilot);
}
fn drain(scene: &mut Scene, capture: &mut Capture, notices: &[Notice], ids: &BTreeMap<Vec<u8>,Vec<u8>>) {
    let mut actual: BTreeMap<(String,Vec<u8>),(infinity_wire::protocol::Notice,Vec<i64>)> = BTreeMap::new();
    for (pilot, stream) in scene.pilots.iter().zip(&mut scene.streams) {
        while let Ok(frame) = stream.rx.try_recv() {
            capture.received_frame(pilot.ids.character,&frame);
            let (envelope, message) = crate::gateway::tests::decode_notice(&frame);
            let key = (message.descriptor().full_name().to_owned(),message.encode_to_vec());
            let row = actual.entry(key).or_insert_with(|| (envelope,Vec::new()));
            row.1.push(pilot.ids.character);
        }
    }
    assert_eq!(actual.len(),notices.len(),"unexpected/missing notice union, including denied listeners");
    for notice in notices {
        let mut expected = notice.message.clone(); replace_ids(&mut expected,ids);
        let key = (expected.descriptor().full_name().to_owned(),expected.encode_to_vec());
        let (envelope,mut recipients) = actual.remove(&key).unwrap_or_else(|| panic!("missing notice {}",notice.id));
        recipients.sort_unstable();
        capture.notice(&notice.id,notice.actor,&recipients,&envelope);
        assert_eq!(recipients,notice.recipients,"{}: full actual recipients/privacy",notice.id);
    }
    assert!(actual.is_empty());
}
async fn resolve_goal(scene: &Scene,capture: &mut Capture,name: &str,symbol: &str,asset_symbol: Option<&str>,
    placeholder: [u8;16],asset_placeholder: [u8;16],ids: &mut BTreeMap<Vec<u8>,Vec<u8>>,kind:&str) -> String {
    let application = scene.pilots[0].application.to_vec();
    let rows = scene.db.query("SELECT project_id::text AS project_id FROM game.corporation_projects WHERE creator_id=$1 AND application=$2 AND draft->>'name'=$3 ORDER BY project_id LIMIT 2",
        &[&scene.actor(0),&application,&name]).await.unwrap();
    assert_eq!(rows.len(),1,"bounded independent fixture/caller/application/name lookup");
    let id: String = rows[0].get("project_id");
    let bytes = super::model::uuid(&id).unwrap();
    let value = json!(hex(&bytes));
    let selector = json!({"creator":scene.actor(0),"application":hex(&application),"name":name});
    capture.resolve(symbol,kind,value.clone(),"bounded durable fixture draft lookup",selector,2,vec![json!({"value":value})]);
    ids.insert(placeholder.to_vec(),bytes.to_vec());
    if let Some(symbol) = asset_symbol {
        let rows = infinity_storage::dao::projects::pools::for_project(&scene.db,&id).await.unwrap();
        assert_eq!(rows.len(),1);
        let bytes = super::model::uuid(&rows[0].asset_id).unwrap();
        let value = json!(hex(&bytes));
        capture.resolve(symbol,"asset_uuid",value.clone(),"bounded project pool identity lookup",
            json!({"project":id,"pool_index":0}),1,vec![json!({"value":value})]);
        ids.insert(asset_placeholder.to_vec(),bytes.to_vec());
    }
    id
}
fn drain_ancillary(scene:&mut Scene,capture:&mut Capture,actor_pilot:usize){
    let actor=scene.actor(actor_pilot);
    for pilot in &mut scene.pilots{while let Ok((event,args))=pilot.notifications.try_recv(){capture.ancillary(actor,pilot.ids.character,&event,args);}}
}
