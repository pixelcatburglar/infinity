//! Three independent real-dispatch processes for fusion, renewal and erasure.
//! Uses startup SDE and isolated game fixtures; raw captures mirror the original
//! dynamic-item and repairable-ship client calls. No lifecycle flags are seeded.
use super::*;
use super::capture::{self, Capture, CREATED, WITHDRAWN, REMUTATED, GROUP, MEMBER};
use crate::client::Client;
use infinity_service::{items::{load_items, item_row}, call::notify_error};
use infinity_storage::dao::items::{loading::{Item, ItemQuery}, creation, transfers, soul_bound};
use infinity_core::{consts::{IX_LOCATION_ID, IX_STACK_SIZE, IX_TYPE_ID, MUTATOR_CLEAR_TYPE_ID}, messages::dynamic_items as msg};
use serde_json::{json, Value as Json};
mod fusion_flow;
mod renewal_flow;
mod erasure_flow;

type Receiver = tokio::sync::mpsc::UnboundedReceiver<(String,Vec<Value>)>;
const SERVICE: &str = "dynamicItemService";

#[tokio::test]
#[ignore = "requires isolated loaded SDE; run as one exact process"]
async fn fusion_lifecycle() { fusion_flow::run().await; }
#[tokio::test]
#[ignore = "requires isolated loaded SDE; run as one exact process"]
async fn renewal_lifecycle() { renewal_flow::run().await; }
#[tokio::test]
#[ignore = "requires isolated loaded SDE; run as one exact process"]
async fn erasure_lifecycle() { erasure_flow::run().await; }

async fn client(f: &Fixture) -> (Client,tokio::net::TcpStream,Receiver) {
    let world=crate::space::World::new(f.db.clone(),f.sde.clone(),1);
    let login=crate::handshake::Login {user_id:f.account,user_name:"mutation-lifecycle".into(),role:0,client_id:f.owner,session_id:f.owner,language_id:"EN".into()};
    let (_,peer,mut c)=crate::services::tests::connected_client(f.db.clone(),f.sde.clone(),world,Arc::new(infinity_config::Config::default()),login).await;
    c.session.apply(vec![("userid",Value::Int(f.account)),("charid",Value::Int(f.owner)),("shipid",Value::Int(f.ship)),("stationid",Value::Int(f.station))]);
    let (tx,rx)=tokio::sync::mpsc::unbounded_channel();c.world.register_pilot(f.owner,tx);(c,peer,rx)
}
async fn item(db: &Db,sde: &Sde,id:i64)->Item {load_items(db,sde,ItemQuery::Id(id)).await.unwrap().pop().unwrap()}
fn projected(sde:&Sde,id:i64,ty:i32,owner:i64,location:i64,flag:i32,quantity:i64,singleton:bool)->Item {
    let data=sde.types.get(ty).unwrap();
    Item {item_id:id,type_id:ty,owner_id:owner,location_id:location,flag_id:flag,quantity,singleton,group_id:i64::from(data.group_id.unwrap()),category_id:i64::from(data.category_id.unwrap()),custom_info:None,binding_owner:None}
}
fn change(c:&Client,item:&Item,changes:Vec<(i64,Value)>)->Json {
    capture::notice(c,"OnItemChange",capture::typed(&Value::Tuple(vec![item_row(item),infinity_service::items::item_change_dict(changes),Value::None])),false)
}
fn consumed(c:&Client,input:&Item,n:i64)->Json {
    if n==input.quantity {
        let (row,delta)=infinity_service::items::removed_payload(input.clone());
        capture::notice(c,"OnItemChange",capture::typed(&Value::Tuple(vec![row,delta,Value::None])),false)
    } else {
        let mut after=input.clone();after.quantity-=n;
        change(c,&after,vec![(IX_STACK_SIZE,Value::Int(input.quantity))])
    }
}
fn bound(c:&Client,id:i64)->Json {
    capture::notice(c,"OnSoulBoundChanged",capture::typed(&Value::Tuple(vec![infinity_service::soul_bound::binding_value(id,c.session.int("charid").unwrap(),true)])),true)
}
fn damaged(c:&Client,id:i64)->Json {
    capture::notice(c,"OnDynamicItemDamagedChange",capture::typed(&Value::Tuple(vec![Value::Dict(vec![(Value::Int(id),Value::None)])])),true)
}
fn creation_notices(c:&Client,inputs:&[(Item,i64)],result:&Item,is_bound:bool)->Vec<Json> {
    let mut inputs=inputs.to_vec();inputs.sort_by_key(|(i,_)|(i.item_id<0,i.item_id.unsigned_abs()));
    let mut result_notices:Vec<_>=inputs.iter().map(|(i,n)|consumed(c,i,*n)).collect();
    result_notices.push(change(c,result,vec![(IX_LOCATION_ID,Value::Int(0))]));
    if is_bound {result_notices.push(bound(c,result.item_id));}result_notices
}
fn ok(c:&Client,id:&str,method:&str,args:Vec<Value>,expected:Json,notices:Vec<Json>)->Json {capture::step(c,id,SERVICE,method,args,expected,Json::Null,notices)}
fn refuse(c:&Client,id:&str,method:&str,args:Vec<Value>,message:&str)->Json {capture::step(c,id,SERVICE,method,args,capture::typed(&Value::None),capture::error(notify_error(message)),vec![])}
async fn call(cap:&mut Capture,c:&mut Client,rx:&mut Receiver,id:&str,method:&str,args:Vec<Value>)->Value {cap.call(c,rx,id,SERVICE,method,args).await}
fn raw_bounds(sde:&Sde,mutator:i32,ensured:&[i32])->BTreeMap<i32,(f64,f64)> {
    sde.dynamic_items.get(mutator).unwrap().attributes.iter().map(|(&id,r)| {
        let (mut lo,mut hi)=(r.min.min(r.max),r.min.max(r.max));
        if ensured.contains(&id) {if r.high_is_good {lo=lo.max(1.0);} else {hi=hi.min(1.0);}}
        (id,(lo,hi))
    }).collect()
}
fn info_expected(f:&Fixture,id:i64,disabled:bool,hull:Option<f64>,ensured:&[i32],level:i32)->Json {
    let mut attrs:BTreeMap<_,_>=f.sde.types.attributes(f.source_type).map(|(id,v)|(id,capture::typed(&Value::Float(v)))).collect();
    let data=f.sde.types.get(f.source_type).unwrap();
    for id in [infinity_core::consts::dogma::ATTR_MASS,infinity_core::consts::dogma::ATTR_CAPACITY,infinity_core::consts::dogma::ATTR_VOLUME,infinity_core::consts::dogma::ATTR_RADIUS] {
        if let Some(v)=data.fit_attribute(id) {attrs.entry(id).or_insert_with(||capture::typed(&Value::Float(v)));}
    }
    for id in [ATTR_HULL_DAMAGE,infinity_core::consts::dogma::ATTR_ARMOR_DAMAGE,infinity_core::consts::dogma::ATTR_SHIELD_CHARGE,infinity_core::consts::dogma::ATTR_CHARGE] {attrs.remove(&id);}
    let bounds=raw_bounds(&f.sde,f.mutator_type,ensured);
    for (&attr,&(lo,hi)) in &bounds {
        let base=base_attribute(Some(data),f.sde.dogma.attribute(attr),attr);
        let (a,b)=if disabled {(base,base)}else{(base*factor(&f.sde,f.mutator_type,attr,lo,level),base*factor(&f.sde,f.mutator_type,attr,hi,level))};
        attrs.insert(attr,capture::node_range(a.min(b),a.max(b)));
    }
    if let Some(v)=hull {attrs.insert(ATTR_HULL_DAMAGE,capture::typed(&Value::Float(v)));}
    let dict=|entries:Vec<(i32,Json)>|json!({"type":"dict","items":entries.into_iter().map(|(id,node)|json!([capture::typed(&Value::Int(i64::from(id))),node])).collect::<Vec<_>>()});
    let modifiers=dict(bounds.into_iter().map(|(id,(lo,hi))|(id,capture::node_range(lo,hi))).collect());
    let attributes=dict(attrs.into_iter().collect());
    json!({"type":"keyval","class":"utillib.KeyVal","fields":[["itemID",capture::typed(&Value::Int(id))],["typeID",capture::typed(&Value::Int(i64::from(f.result_type)))],["sourceTypeID",capture::typed(&Value::Int(i64::from(f.source_type)))],["mutatorTypeID",capture::typed(&Value::Int(i64::from(f.mutator_type)))],["modifiers",modifiers],["attributes",attributes],["damaged",capture::typed(&Value::Float(if disabled {1.0}else{0.0}))]]})
}
async fn snapshot(db:&Db,sde:&Sde,id:i64,materials:&[i64])->Json {
    let row=item(db,sde,id).await;
    let metadata=dynamic_items::get(db,id).await.unwrap();
    let attrs: BTreeMap<_,_>=dogma::overrides(db,id).await.unwrap().into_iter().map(|a|(a.attribute_id,a.value)).collect();
    let physical=infinity_storage::dao::repairable_ship::ItemId::new(id).unwrap();
    let life=infinity_storage::dao::items::service_life::get_many(db,&[physical]).await.unwrap().get(&physical).copied().unwrap_or(0.0);
    let mut quantities=serde_json::Map::new();
    for &material in materials {
        let n=db.query_opt("SELECT quantity FROM game.items WHERE item_id=$1",&[&material]).await.unwrap().map_or(0,|r|r.get::<_,i64>("quantity"));quantities.insert(material.to_string(),json!(n));
    }
    json!({"item_id":id,"type_id":row.type_id,"owner":row.owner_id,"location":row.location_id,"flag":row.flag_id,"singleton":row.singleton,
        "disabled":metadata.as_ref().map(|m|m.mutation_disabled),"hull":attrs.get(&ATTR_HULL_DAMAGE).copied().unwrap_or(0.0),"life":life,"materials":quantities,
        "modifiers":metadata.map(|m|m.modifiers),"bound":soul_bound::bindings(db,&[id]).await.unwrap().get(&id).copied()})
}
fn state(id:&str,expected:Json)->Json {json!({"id":id,"expected":expected})}
fn same(left:Json,right:Json)->Json {json!({"op":"same","left":left,"right":right})}
fn different(left:Json,right:Json)->Json {json!({"op":"different","left":left,"right":right})}
fn delta(before:Json,after:Json,amount:i64)->Json {json!({"op":"delta","before":before,"after":after,"amount":amount})}
fn guarantee(sde:&Sde,mutator:i32)->Vec<i32> {
    let m=sde.dynamic_items.get(mutator).unwrap();
    let mut valid:Vec<_>=m.attributes.iter().filter(|(_,r)|r.can_ensure_good && if r.high_is_good {r.min.max(r.max)>=1.0}else{r.min.min(r.max)<=1.0}).collect();
    valid.sort_by_key(|(id,r)|(r.high_is_good,**id));
    assert!(valid.first().is_some_and(|(_,r)|!r.high_is_good),"low-is-good guarantee fixture");
    valid.into_iter().take(usize::try_from(m.can_ensure_good_attribute_count).unwrap()).map(|(&id,_)|id).collect()
}

fn bonuses(sde:&Sde,mutator:i32)->(f64,f64) {
    use infinity_core::consts::dogma::dynamic_items::{ATTR_MUTATOR_GOOD_MULTIPLIER_BONUS,ATTR_MUTATOR_BAD_DECREASE_BONUS};
    let m=sde.dynamic_items.get(mutator).unwrap();
    let bonus=|skill:Option<i32>,attr|skill.and_then(|id|sde.types.get(id)).and_then(|ty|ty.fit_attribute(attr)).unwrap_or(0.0);
    (bonus(m.good_mutator_skill_type_id,ATTR_MUTATOR_GOOD_MULTIPLIER_BONUS),bonus(m.bad_mutator_skill_type_id,ATTR_MUTATOR_BAD_DECREASE_BONUS))
}
fn factor(sde:&Sde,mutator:i32,attr:i32,raw:f64,level:i32)->f64 {
    let (good,bad)=bonuses(sde,mutator);let high=sde.dynamic_items.get(mutator).unwrap().attributes[&attr].high_is_good;
    let deviation=raw-1.0;let favorable=if high {deviation>=0.0}else{deviation<=0.0};
    1.0+deviation*if favorable {1.0+f64::from(level)*good/100.0}else{(1.0-f64::from(level)*bad/100.0).max(0.0)}
}

fn identity(id:i64)->Json {
    let node=capture::typed(&Value::Int(id));
    if node["type"]=="binding" {json!({"binding":node["name"]})}else{json!(id)}
}
fn snapshot_expected(row:&Item,disabled:Option<bool>,hull:Json,life:Json,materials:&BTreeMap<i64,i64>,raw:Option<&BTreeMap<i32,(f64,f64)>>,binding:Option<i64>)->Json {
    let modifiers=raw.map(|raw|raw.iter().map(|(id,(lo,hi))|(id.to_string(),json!({"range":[lo,hi]}))).collect::<serde_json::Map<_,_>>());
    json!({"item_id":identity(row.item_id),"type_id":row.type_id,"owner":row.owner_id,"location":identity(row.location_id),"flag":row.flag_id,"singleton":row.singleton,
        "disabled":disabled,"hull":hull,"life":life,"materials":materials.iter().map(|(id,n)|(id.to_string(),json!(n))).collect::<serde_json::Map<_,_>>(),"modifiers":modifiers,"bound":binding})
}

async fn move_fixture(f:&Fixture,id:i64,destination:i64,flag:i32) {
    let original=item(&f.db,&f.sde,id).await;let owner=f.owner;
    f.db.transaction(move |tx,_:&mut Outbox| {let original=original.clone();Box::pin(async move {
        assert!(infinity_storage::dao::items::inventory::move_item(tx,&original,destination,flag,owner,true).await.map_err(infinity_service::call::db_err)?);Ok::<_,CallError>(())
    })},|(),_|async {Ok(())}).await.unwrap();
}
async fn cleanup(f:&Fixture,c:&Client) {
    c.world.unregister_pilot_generation(f.owner,None);
    let fixture=crate::services::tests::fixture::Fixture {account:f.account,character:f.owner};
    let rows=crate::services::tests::fixture::capture_fixture_rows(&f.db,&[fixture],&[f.source,f.mutator,f.ship]).await.unwrap();
    crate::services::tests::fixture::cleanup(&f.db,fixture).await.unwrap();
    crate::services::tests::fixture::assert_fixture_removed(&f.db,&rows).await.unwrap();
}
