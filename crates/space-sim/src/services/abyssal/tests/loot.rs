//! Actual optional-target combat, overfull cargo refusal and ordinary pickup.
use super::super::{fixture::{Scene,Pilot,approach},flow,capture::Capture};
use infinity_core::consts::*;
use infinity_service::call::{Call,CallError};
use infinity_storage::dao::{abyssal,items::loading::{self,ItemQuery}};
use marshal::Value;

async fn binding(client:&mut crate::client::Client,root:i64)->Value {
    let reply=crate::services::dispatch(client,&Call {request:None,service:"invbroker",method:"GetInventoryFromId",
        args:&[Value::Int(root)],kwargs:&Value::Dict(vec![]),bound:false,bind_params:None}).await.unwrap();
    let Value::Callback(callback)=reply else{panic!("real inventory binding")};
    let key=marshal::loads(callback.as_bytes().unwrap()).unwrap().items().unwrap()[0].as_text().unwrap().into_owned();
    client.bound[&key].1.clone()
}

pub(super) async fn take(scene:&Scene,capture:&mut Capture,pilot:&mut Pilot)->(i64,i64) {
    Box::pin(async move {
    let run=pilot.run.unwrap();
    let targets=abyssal::objects::list(&scene.db,run).await.unwrap();
    let target=targets.iter().find(|o|o.room==1&&o.kind==abyssal::types::ObjectKind::LootTarget).unwrap();
    let system=pilot.client.session.int("solarsystemid").unwrap();
    let owner=pilot.owner.character;
    let before=scene.db.query("SELECT item_id FROM game.items WHERE owner_id=$1 AND location_id=$2 AND type_id=$3",&[&owner,&system,&TYPE_CARGO_CONTAINER]).await.unwrap()
        .iter().map(|r|r.get::<_,i64>("item_id")).collect::<std::collections::BTreeSet<_>>();
    approach(&mut pilot.client,target.object_id).await;
    crate::services::tests::fixture::combat::kill(&mut pilot.client,pilot.loadout.as_ref().unwrap(),target.object_id).await;
    let object=abyssal::objects::get(&scene.db,target.object_id).await.unwrap().unwrap();
    assert!(object.accepted_death_at.is_some()&&object.loot_claimed_at.is_some());
    let created=scene.db.query("SELECT item_id FROM game.items WHERE owner_id=$1 AND location_id=$2 AND type_id=$3",&[&owner,&system,&TYPE_CARGO_CONTAINER]).await.unwrap()
        .iter().map(|r|r.get::<_,i64>("item_id")).filter(|id|!before.contains(id)).collect::<Vec<_>>();
    assert_eq!(created.len(),1,"one optional-target death creates one real loot root");
    let root=created[0];
    approach(&mut pilot.client,root).await;
    let loot=loading::load_items(&scene.db,ItemQuery::Location(root)).await.unwrap();
    assert!(!loot.is_empty(),"actual sampled cache inventory");
    let frozen=loot.iter().map(|i|(i.item_id,i.type_id,i.owner_id,i.location_id,i.quantity)).collect::<Vec<_>>();
    let (expander,filler)=pilot.cargo_fill.unwrap();
    crate::services::tests::fixture::combat::dogma(&mut pilot.client,"TakeModuleOffline",&[Value::Int(pilot.owner.ship),Value::Int(expander)]).await.unwrap();
    let bind=binding(&mut pilot.client,pilot.owner.ship).await;
    let ids=Value::list(loot.iter().map(|i|Value::Int(i.item_id)));
    let args=[ids,Value::Int(root)];
    let kwargs=Value::dict([("flag",Value::Int(i64::from(FLAG_CARGO)))]);
    let result=crate::services::dispatch(&mut pilot.client,&Call {request:None,service:"invInventory",method:"MultiAdd",
        args:&args,kwargs:&kwargs,bound:true,bind_params:Some(&bind)}).await;
    assert!(matches!(result,Err(CallError::User {ref msg,..}) if msg==infinity_core::messages::MSG_NOT_ENOUGH_CARGO_SPACE),"real hold-capacity refusal: {result:?}");
    assert_eq!(loading::load_items(&scene.db,ItemQuery::Location(root)).await.unwrap().iter()
        .map(|i|(i.item_id,i.type_id,i.owner_id,i.location_id,i.quantity)).collect::<Vec<_>>(),frozen,"full hold loses no loot");
    let ship_bind=Value::tuple([Value::Int(system),Value::Int(i64::from(GROUP_SOLAR_SYSTEM))]);
    let jettison_args=[Value::list([Value::Int(filler)])];
    let jettison=crate::services::ship::dispatch(&mut pilot.client,&Call {request:None,service:"ship",method:"Jettison",
        args:&jettison_args,kwargs:&Value::None,bound:true,bind_params:Some(&ship_bind)}).await.unwrap().unwrap();
    assert_eq!(jettison,Value::tuple([Value::list([Value::Int(filler)]),Value::list([])]),"ordinary jettison removes the cargo filler");
    crate::services::dispatch(&mut pilot.client,&Call {request:None,service:"invInventory",method:"MultiAdd",
        args:&args,kwargs:&kwargs,bound:true,bind_params:Some(&bind)}).await.unwrap();
    for original in loot {
        let item=loading::load_items(&scene.db,ItemQuery::Id(original.item_id)).await.unwrap().pop().unwrap();
        assert_eq!((item.owner_id,item.location_id,item.flag_id,item.quantity),(owner,pilot.owner.ship,FLAG_CARGO,original.quantity));
    }
    assert!(loading::load_items(&scene.db,ItemQuery::Location(root)).await.unwrap().is_empty());
    assert_eq!(abyssal::objects::get(&scene.db,target.object_id).await.unwrap().unwrap(),object,"pickup does not rearm optional reward");
    flow::ready(capture,pilot,"full-hold-loot-retained-and-picked-up",vec!["loot-full"]).await;
    let jetcan=loading::load_items(&scene.db,ItemQuery::Id(filler)).await.unwrap().pop().unwrap().location_id;
    let lifecycle=infinity_storage::dao::items::space_items::get(&scene.db,jetcan).await.unwrap().expect("real Jettison root owns a lifecycle");
    (jetcan,lifecycle.deployment_id)
    }).await
}
