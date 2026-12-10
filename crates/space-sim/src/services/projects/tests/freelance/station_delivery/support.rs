//! Station request and strict physical-notice oracle helpers.
//! All owner/type/quantity/flag/destination values are pre-operation inputs.
use super::*;
use super::super::{allocations,oracle::Project};
use infinity_core::consts::{FLAG_HANGAR,IX_LOCATION_ID,IX_FLAG,IX_OWNER_ID};

pub(super) fn configuration(kind:i32,station:i64)->DynamicMessage{
    let mut value=super::super::configuration("DeliverItem");
    let mut parameter=crate::gateway::message::child(&value.descriptor(),"parameters").unwrap();put(&mut parameter,"key",P::String("delivery".into()));
    nested(&mut parameter,"corporation_item_delivery",|delivery|{
        for(field,tag,id)in[("item_type","item_type",i64::from(kind)),("corporation_office_location","station",station)]{
            nested(delivery,field,|matcher|{
                let mut entry=crate::gateway::message::child(&matcher.descriptor(),"values").unwrap();
                put(&mut entry,"value_type",P::String(tag.into()));put(&mut entry,"values",P::List(vec![P::String(id.to_string())]));
                put(matcher,"values",P::List(vec![P::Message(entry)]));
            });
        }
    });put(&mut value,"parameters",P::List(vec![P::Message(parameter)]));value
}
pub(super) fn delivery(scene:&Scene,project:&Project,id:&str,allocated:[u8;16],source:i64,quantity:u32)->Operation{
    let mut request=named(&format!("{DELIVERY}DeliverRequest"));identifier(&mut request,"project",&project.id);
    sequential(&mut request,"item",source);put(&mut request,"quantity",P::U32(quantity));
    nested(&mut request,"delivery_location",|location|sequential(location,"station",scene.station));
    nested(&mut request,"item_location",|location|{sequential(location,"item",scene.station);nested(location,"flag",|flag|put(flag,"value",P::U64(FLAG_HANGAR.try_into().unwrap())));});
    let mut payload=response(&request);nested(&mut payload,"escrowed",|result|identifier(result,"delivery",&allocated));
    let kwargs=json!({"project_id":uuid(&project.id),"item_id":source,"quantity":quantity,"flag_id":FLAG_HANGAR,"location_id":scene.station,"location_is_station":true,"item_location_id":scene.station});
    let mut result=ok(id,request,3,project.created,payload,client("deliver_item",kwargs,uuid(&allocated)));result.allocation=Some((allocated,[0;16],false));result
}
pub(super) fn status(id:&str,project:&[u8;16],delivery:&[u8;16],at:i64,state:&str,amounts:Option<(u32,u32)>)->Operation{
    let mut request=named(&format!("{DELIVERY}GetStatusRequest"));identifier(&mut request,"delivery",delivery);let mut payload=response(&request);
    nested(&mut payload,state,|value|if let Some((delivered,returned))=amounts{put(value,"quantity_delivered",P::U32(delivered));put(value,"quantity_returned",P::U32(returned));});
    let mut native=client("get_status",json!({"delivery":{"$delivery":{"project_id":uuid(project),"delivery_id":uuid(delivery)}}}),Value::Null);
    native["delivery_result"]=json!({"status":match state{"escrowed"=>1,"succeeded"=>2,"failed"=>3,_=>panic!("invalid authored status")},"quantity_delivered":amounts.map(|a|a.0),"quantity_returned":amounts.map(|a|a.1)});
    ok(id,request,3,at,payload,native)
}
pub(super) fn inventory(scene:&Scene,id:&str,actor:i64,recipient:i64,item:Value,kind:i32,quantity:i64,owner:i64,location:Value,flag:i32,changes:Value,selectors:Value)->Value{
    let metadata=scene.gateway.world.sde().types.get(kind).unwrap();
    let row=json!({"header":["itemID","typeID","ownerID","locationID","flagID","quantity","groupID","categoryID","customInfo"],"rows":[[item,kind,owner,location,flag,quantity,metadata.group_id.unwrap(),metadata.category_id.unwrap(),null]]});
    let mut result=expected(id,"marshal_notice","OnItemChange","pre-operation physical custody and conservation",actor,&[recipient],json!([row,changes,null]),json!({}));
    if selectors.as_object().is_some_and(|selectors|!selectors.is_empty()){result["allocation_selectors"]=selectors;}result
}
pub(super) fn changes(location:Value,flag:i32,owner:i64)->Value{
    Value::Object([(IX_LOCATION_ID.to_string(),location),(IX_FLAG.to_string(),json!(flag)),(IX_OWNER_ID.to_string(),json!(owner))].into_iter().collect())
}
pub(super) async fn send_delivery(scene:&mut Scene,capture:&mut Capture,operation:&Operation,ids:&mut BTreeMap<Vec<u8>,Vec<u8>>,spec:&Value)->(String,i64){
    let mut request=operation.request.clone();replace_ids(&mut request,ids);let pilot=&scene.pilots[3];let actor=pilot.ids.character;
    capture.request(&format!("{}.request",operation.id),actor,&request);
    let reply=crate::gateway::corporation_projects::tests::send_at(&scene.gateway,&request,pilot.ids.account,actor,pilot.application,operation.at).await;
    capture.response(&format!("{}.response",operation.id),actor,&request,&reply);assert_eq!((reply.status_code,reply.status_message.as_str()),(200,""));
    let project=request.get_field_by_name("project").unwrap();let bytes=project.as_message().unwrap().get_field_by_name("uuid").unwrap().as_bytes().unwrap().to_vec();
    let project=crate::services::projects::model::id_text(bytes.as_slice().try_into().unwrap());let source=spec["source_item_id"].as_i64().unwrap();let quantity=spec["quantity"].as_i64().unwrap();
    let rows=scene.db.query("SELECT delivery_id::text AS delivery_id FROM game.freelance_project_deliveries WHERE project_id=$1::text::uuid AND character_id=$2 AND source_item_id=$3 AND requested=$4 ORDER BY delivery_id LIMIT 2",&[&project,&actor,&source,&quantity]).await.unwrap();assert_eq!(rows.len(),1);
    let delivery:String=rows[0].get("delivery_id");let bytes=crate::services::projects::model::uuid(&delivery).unwrap();let symbol=spec["delivery_symbol"].as_str().unwrap();let value=json!(hex(&bytes));
    capture.resolve(symbol,"delivery_uuid",value.clone(),"bounded durable delivery/source lookup",json!({"project":project,"character_id":actor,"source_item_id":source,"quantity":quantity}),2,vec![json!({"value":value})]);
    ids.insert(operation.allocation.unwrap().0.to_vec(),bytes.to_vec());
    let escrow=allocations::resolve(scene,capture,&format!("{}.escrow",operation.id),spec,&delivery,None).await;
    let mut expected=operation.response.clone().unwrap();replace_ids(&mut expected,ids);let payload=reply.payload.unwrap();assert_eq!(DynamicMessage::decode(expected.descriptor(),payload.value.as_slice()).unwrap(),expected);
    drain(scene,capture,&operation.notices,ids);drain_ancillary(scene,capture,3);(delivery,escrow)
}
