//! Real maximum eligibility, with an optional actual published expert producer.
//! Absence of a management expert in retail data is reported, not replaced with
//! authored SDE rows or a fake successful installation.
use super::{Fixture,capture,service,native};
use crate::gateway::{self,message,mercenary_dens as api};
use infinity_core::{consts::FLAG_CARGO,time::filetime_now};
use marshal::Value;
use serde_json::json;

pub(super) async fn expert(f:&Fixture,gateway:&gateway::Gateway,capture:&mut capture::Capture,client:&mut crate::client::Client) {
    let policy=service::production::current().unwrap();
    let candidate=f.resources.sde.expert_systems.iter().find_map(|definition|
        (!definition.hidden&&!definition.retired&&f.resources.sde.types.get(definition.type_id).is_some_and(|ty|ty.published==Some(true))).then(||definition.skills.iter().find(|(skill,_)|*skill==policy.skill_type)
            .map(|(_,level)|(definition.type_id,*level))).flatten());
    let Some((type_id,level))=candidate else {
        eprintln!("NOT COVERED: no actual published expert-system producer grants mercenary-den management");return;
    };
    let item=infinity_storage::dao::items::transfers::insert(&f.resources.db,type_id,f.ids.characters[0],client.session.int("shipid").unwrap(),FLAG_CARGO,1).await.unwrap();
    native::call(client,"expertSystemMgr","ConsumeExpertSystem",&[Value::Int(item)],false,None,&Value::None).await.unwrap();
    let current=service::authority::maximum(&f.resources.db,&f.resources.sde,f.ids.characters[0],filetime_now()).await.unwrap();
    assert_eq!(current.0,(i64::from(level)*policy.dens_per_skill_level).min(policy.absolute_maximum));
    capture.response(gateway,message::named(api::MAXIMUM).unwrap(),f.ids.account,f.ids.characters[0],
        "maximum-actual-expert",200,json!([current.0,current.1])).await;
}
