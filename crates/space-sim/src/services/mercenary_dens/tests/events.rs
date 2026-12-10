//! Delivered scene and private-notice capture, checked against committed rows.
//! Unknown scene commands are ignored, never rebuilt as client packets.
use super::{capture,Fixture,service};
use infinity_storage::dao::mercenary_dens::{self,Row};
use marshal::Value;
use serde_json::{json,Value as Json};
use prost_reflect::ReflectMessage;

/// Freeze independently committed fields and the publication phase's clock,
/// never the later time at which a queued packet happens to be consumed.
#[derive(Clone)]
pub(in crate::services::sovereignty::tests::integration::mercenary_den_economy) struct Snapshot {
    item:i64,revision:i64,sampled_at:i64,expected:Json,
}
impl Snapshot {
    pub(in crate::services::sovereignty::tests::integration::mercenary_den_economy) fn at(row:&Row,at:i64)->Self {
        let active=at>=row.activation_at;
        Self {item:row.item_id,revision:row.revision,sampled_at:at,
            expected:json!({"itemID":row.item_id,"typeID":row.type_id,"ownerID":row.owner_id,
                "component_activate":[active,if active {None}else{Some(row.activation_at)}],
                "component_reinforce":[row.reinforced_until.is_some(),row.reinforced_until]})}
    }
}
fn scalar(v:&Value)->Json {
    match v {Value::None=>Json::Null,Value::Bool(v)=>json!(v),Value::Int(v)=>json!(v),
        Value::Tuple(v)|Value::List(v)=>Json::Array(v.iter().map(scalar).collect()),
        _=>panic!("unexpected den slim scalar {v:?}")}
}
fn check_slim<'a>(actual:&Value,rows:impl Iterator<Item=&'a Snapshot>+Clone)->Option<&'a Json> {
    let Value::Instance(_,fields)=actual else {panic!("native slim instance")};
    let item=fields.get("itemID").and_then(Value::as_int).unwrap();
    if !rows.clone().any(|row|row.item==item) {return None;}
    for field in ["component_activate","component_reinforce"] {
        let Value::Tuple(values)=fields.get(field).unwrap() else {panic!("strict component tuple")};
        assert_eq!(values.len(),2,"strict component tuple arity");
        assert!(matches!(values[0],Value::Bool(_)));
    }
    let projection=Json::Object(["itemID","typeID","ownerID","component_activate","component_reinforce"]
        .into_iter().map(|field|(field.to_owned(),scalar(fields.get(field).expect(field)))).collect());
    // The packet selects an independently frozen boundary snapshot; no field
    // of its expected payload is manufactured from the decoded packet.
    let row=rows.clone().find(|row|row.item==item&&row.expected==projection).unwrap_or_else(|| {
        panic!("slim {projection} does not match this publication window: {:?}",
            rows.filter(|row|row.item==item).map(|row|(row.revision,row.sampled_at,&row.expected)).collect::<Vec<_>>())
    });
    Some(&row.expected)
}
pub(in crate::services::sovereignty::tests::integration::mercenary_den_economy) struct Scene {
    system:i64,rx:tokio::sync::mpsc::UnboundedReceiver<crate::space::SceneDelivery>,previous:Vec<Snapshot>,
}
impl Scene {
    pub(in crate::services::sovereignty::tests::integration::mercenary_den_economy) fn new(system:i64,rx:tokio::sync::mpsc::UnboundedReceiver<crate::space::SceneDelivery>)->Self {
        Self {system,rx,previous:Vec::new()}
    }
    pub(in crate::services::sovereignty::tests::integration::mercenary_den_economy) async fn capture(&mut self,f:&Fixture,capture:&mut capture::Capture,current:&[Snapshot],phase:&str) {
        let (ack,receipt)=tokio::sync::oneshot::channel();
        f.resources.world.with(self.system,move |actor|actor.queue_destiny_flush(ack)).await.unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(5),receipt).await.expect("scene publication prefix flush").unwrap();
        // Only the last completed prefix and this committed boundary can own
        // queued slims. Retire old expectations once the actual prefix drains.
        let rows=self.previous.iter().chain(current.iter());
        let mut ordinal=0;
        while let Ok(delivery)=self.rx.try_recv() {
            let crate::space::SceneDelivery::Destiny(batch)=delivery else {continue;};
            for event in batch.events() {
                let call=event.items().unwrap()[1].items().unwrap();
                let name=call[0].as_text().unwrap();let args=call[1].items().unwrap();
                let expected=match name.as_ref() {
                    "AddBalls"=>{
                        let chunk=args[0].items().unwrap();let slims=chunk[1].items().unwrap();
                        let mut expected=Vec::new();let mut relevant=true;
                        for value in slims {
                            let Some(slim)=check_slim(value,rows.clone()) else {relevant=false;break;};
                            expected.push(slim.clone());
                        }
                        if !relevant||expected.is_empty(){continue;}
                        assert!(matches!(&chunk[2],Value::Dict(v) if v.is_empty()));
                        json!({"slims":expected,"damage_ids":[]})
                    },
                    "OnSlimItemChange"=>{
                        let item=args[0].as_int().unwrap();
                        let Some(slim)=check_slim(&args[1],rows.clone()) else {continue;};
                        assert_eq!(slim["itemID"],item);
                        json!({"item_id":item,"slim":slim})
                    },
                    "RemoveBalls"=>{
                        let ids:Vec<_>=args[0].items().unwrap().iter().map(|v|v.as_int().unwrap()).collect();
                        if !ids.iter().all(|id|rows.clone().any(|row|row.item==*id)){continue;}
                        json!({"item_ids":ids})
                    },
                    _=>continue,
                };
                capture.event(&format!("{phase}/scene/{ordinal}"),&name,args,expected);ordinal+=1;
            }
        }
        self.previous=current.to_vec();
    }
}
pub(in crate::services::sovereignty::tests::integration::mercenary_den_economy) async fn notices(f:&Fixture,capture:&mut capture::Capture,rx:&mut tokio::sync::mpsc::Receiver<bytes::Bytes>,phase:&str) {
    let mut latest=std::collections::BTreeMap::new();
    while let Ok(frame)=rx.try_recv() {
        let (_,notice)=crate::gateway::tests::decode_notice(&frame);
        let kind=notice.descriptor().full_name().to_owned();
        if !kind.starts_with("eve_public.sovereignty.mercenaryden.api."){continue;}
        let item=crate::gateway::mercenary_dens::tests::msg_field(&notice,"mercenary_den").unwrap()
            .get_field_by_name("sequential").unwrap().as_u64().unwrap() as i64;
        latest.insert((kind,item),notice);
    }
    for ((kind,item),notice) in latest {
        let Some(row)=mercenary_dens::get(&f.resources.db,item).await.unwrap() else {continue;};
        let policy=crate::lua::retained_mercenary_dens(&row.content_version).unwrap();
        let p=service::queries::project(&f.resources.db,row,policy).await.unwrap();
        let expected=if kind.ends_with("EvolutionStateChangedNotice") {
            json!({"mercenary_den":item,"evolution_simulation":capture::simulation(&p)})
        }else if kind.ends_with("DefinitionsUpdatedNotice") {
            json!({"mercenary_den":item,"evolution_definition":capture::evolution_definition(&p),"infomorphs_definition":capture::infomorph_definition(&p)})
        }else{continue;};
        capture.notice(&format!("{phase}/{kind}/{item}"),&notice,expected);
    }
}
pub(in crate::services::sovereignty::tests::integration::mercenary_den_economy) fn registration(capture:&mut capture::Capture,rx:&mut tokio::sync::mpsc::UnboundedReceiver<(String,Vec<Value>)>,phase:&str,rows:&[Row],invalid_type:Option<i32>,removed:Option<i64>) {
    let mut ordinal=0;
    while let Ok((name,args))=rx.try_recv() {
        let expected=match name.as_str() {
            "OnMercenaryDenRegistrationSuccess"=>{
                let item=args[1].get("itemID").and_then(Value::as_int).unwrap();
                let row=rows.iter().find(|r|r.item_id==item).unwrap();
                json!({"notifyMsg":infinity_core::messages::mercenary_dens::REGISTRATION_SUCCESS,"notifyArgs":{"itemID":item,"typeID":row.type_id}})
            },
            "OnMercenaryDenRegistrationInvalid"=>json!({"notifyMsg":infinity_core::messages::mercenary_dens::REGISTRATION_INVALID,"notifyArgs":{"typeID":invalid_type.unwrap()}}),
            "OnMyMercenaryDenRemoved"=>json!({"notifyMsg":null,"notifyArgs":{"itemID":removed.unwrap()}}),
            _=>continue,
        };
        capture.event(&format!("{phase}/registration/{ordinal}"),&name,&args,expected);ordinal+=1;
    }
}
