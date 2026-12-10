//! Real office flag184 binding, whole-batch custody, assets and departure settlement.
use super::*;
use marshal::Value as M;
use infinity_core::{consts::{FLAG_CORP_GOAL_DELIVERIES,FLAG_HANGAR,IX_LOCATION_ID,IX_FLAG,IX_OWNER_ID,FILETIME_SECOND,FILETIME_DAY},messages,isk::IskAmount};
use infinity_service::call::{Call,CallError};
use infinity_storage::dao::items::{self,loading::ItemQuery};

fn primitive(value: &M) -> Value {
    match value {
        M::None=>Value::Null,M::Bool(value)=>json!(value),M::Int(value)=>json!(value),
        M::Float(value)=>{assert!(value.is_finite(),"authored native floats must be finite");json!({"ieee754":hex(&value.to_bits().to_be_bytes())})},
        M::Bytes(value)=>json!({"hex":hex(value)}),M::Unicode(value)=>json!(value),
        M::Tuple(values)|M::List(values)=>json!(values.iter().map(primitive).collect::<Vec<_>>()),
        M::Dict(values)=>Value::Object(values.iter().map(|(key,value)| (key.as_text().map(|key|key.into_owned()).or_else(||key.as_int().map(|key|key.to_string())).unwrap(),primitive(value))).collect()),
        other=>panic!("office oracle requires explicit authored native projection: {other:?}"),
    }
}
fn row(id:i64,kind:i32,owner:i64,location:i64,flag:i32,quantity:i64,group:i64,category:i64)->M {
    infinity_service::values::item_descriptor().row(&[M::Int(id),M::Int(i64::from(kind)),M::Int(owner),M::Int(location),M::Int(i64::from(flag)),M::Int(quantity),M::Int(group),M::Int(category),M::None])
}
fn row_json(id:i64,kind:i32,owner:i64,location:i64,flag:i32,quantity:i64,group:i64,category:i64)->Value {
    json!({"header":["itemID","typeID","ownerID","locationID","flagID","quantity","groupID","categoryID","customInfo"],
        "rows":[[id,kind,owner,location,flag,quantity,group,category,null]]})
}
pub(super) struct Rpc {
    pub(super) id:String,pub(super) pilot:usize,pub(super) service:&'static str,pub(super) method:&'static str,pub(super) args:Vec<M>,pub(super) kwargs:M,pub(super) bind:Option<M>,
    pub(super) result:Result<M,(String,Vec<(String,M)>)>,pub(super) projection:Value,pub(super) notices:Vec<Notice>,pub(super) items:Vec<(String,M,Value)>,
    pub(super) at:i64,
}
impl Rpc {
    pub(super) fn records(&self,scene:&Scene)->Vec<Value>{
        let identity=format!("{}.{}",if self.service=="invInventory"{"invbroker"}else{self.service},self.method);
        let actor=scene.actor(self.pilot);
        let mut rows=vec![expected(&format!("{}.request",self.id),"marshal_request",&identity,&self.id,actor,&[],
            json!({"call":[self.args.iter().map(primitive).collect::<Vec<_>>(),primitive(&self.kwargs)],"bound":self.bind.is_some(),"bind":self.bind.as_ref().map(primitive)}),json!({})),
            expected(&format!("{}.response",self.id),if self.result.is_ok(){"marshal_response"}else{"marshal_error"},&identity,&self.id,actor,&[],self.projection.clone(),json!({}))];
        for notice in &self.notices{rows.push(expected(&notice.id,"protobuf_notice",notice.message.descriptor().full_name(),&self.id,notice.actor,&notice.recipients,projection(&notice.message),json!({"result":notice.client})));}
        for (id,_,value) in &self.items {rows.push(expected(id,"marshal_notice","OnItemChange",&self.id,actor,&[actor],value.clone(),json!({})));}
        rows
    }
}
pub(super) async fn rpc(scene:&mut Scene,capture:&mut Capture,operation:&Rpc){
    let identity=format!("{}.{}",if operation.service=="invInventory"{"invbroker"}else{operation.service},operation.method);
    let actor=scene.actor(operation.pilot);
    capture.marshal_request(&format!("{}.request",operation.id),&identity,actor,&operation.args,&operation.kwargs,operation.bind.as_ref());
    let call=Call{request:None,service:operation.service,method:operation.method,args:&operation.args,kwargs:&operation.kwargs,bound:operation.bind.is_some(),bind_params:operation.bind.as_ref()};
    let result=if matches!(operation.method,"Add"|"MultiAdd")&&operation.service=="invInventory"{
        let container=crate::services::inventory::access::Container::Item(scene.office);
        crate::services::inventory::project_deliveries::deposit_at(&scene.pilots[operation.pilot].client,&call,&container,operation.at).await
    }else{crate::services::dispatch(&mut scene.pilots[operation.pilot].client,&call).await};
    capture.received_result(&format!("{}.response",operation.id),&identity,actor,&result);
    match &result{
        Ok(actual)=>capture.marshal(&format!("{}.response",operation.id),"marshal_response",&identity,actor,&[],actual),
        Err(CallError::User{msg,dict})=>{
            let payload=M::tuple([M::str(msg),M::Dict(dict.iter().map(|(key,value)|(M::str(key),value.clone())).collect())]);
            capture.marshal(&format!("{}.response",operation.id),"marshal_error",&identity,actor,&[],&payload);
        },
        Err(_)=>{},
    }
    match (result,&operation.result){
        (Ok(actual),Ok(expected))=>{assert_eq!(&actual,expected,"{}",operation.id);}
        (Err(CallError::User{msg,dict}),Err((expected_msg,expected_dict)))=>{
            assert_eq!((&msg,&dict),(expected_msg,expected_dict),"{}",operation.id);
        }
        pair=>panic!("{} actual RPC outcome differs: {pair:?}",operation.id),
    }
    drain(scene,capture,&operation.notices,&BTreeMap::new());
    let mut actual=Vec::new();
    for pilot in &mut scene.pilots {
        while let Ok((event,args))=pilot.notifications.try_recv(){
            capture.ancillary_observation(actor,pilot.ids.character,&event,&args);
            if event=="OnItemChange"&&!capture.published_inventory(){actual.push((pilot.ids.character,M::Tuple(args)));}else{capture.ancillary(actor,pilot.ids.character,&event,args);}
        }
    }
    assert_eq!(actual.len(),operation.items.len(),"{} full subscribed item notice union",operation.id);
    for ((recipient,payload),(id,expected,_)) in actual.into_iter().zip(&operation.items){
        capture.marshal(id,"marshal_notice","OnItemChange",actor,&[recipient],&payload);
        assert_eq!(recipient,actor);assert_eq!(&payload,expected,"{id}");
    }
}
fn project_notices(scene:&Scene,prefix:&str,goal:&[u8;16],old:u64,new:u64,at:i64,completed:bool)->Vec<Notice>{
    let actor=scene.actor(1);let mut recipients=vec![scene.actor(0),scene.actor(1),scene.actor(2)];recipients.sort_unstable();
    let mut contributed=named("eve_public.goal.contribution.api.ContributedNotice");identifier(&mut contributed,"goal",goal);sequential(&mut contributed,"contributor",actor);timestamp(&mut contributed,"timestamp",at);put(&mut contributed,"previous_progress",P::U64(old));put(&mut contributed,"current_progress",P::U64(new));
    let mut progressed=named("eve_public.goal.api.ProgressedNotice");identifier(&mut progressed,"goal",goal);put(&mut progressed,"current_progress",P::U64(new));
    let mut notices=vec![Notice{id:format!("{prefix}.contributed"),message:contributed,actor,recipients:vec![actor],client:json!([{"uuid":hex(goal)},new-old,new])},Notice{id:format!("{prefix}.progressed"),message:progressed,actor,recipients:recipients.clone(),client:json!([{"uuid":hex(goal)},new])}];
    if completed{let mut message=named("eve_public.goal.api.CompletedNotice");identifier(&mut message,"goal",goal);notices.push(Notice{id:format!("{prefix}.completed"),message,actor,recipients,client:json!([{"uuid":hex(goal)}])});}notices
}
async fn create_delivery(scene:&mut Scene,name:&str,kind:i32,target:u64,deadline:Option<i64>,at:i64)->[u8;16]{
    let mut request=manual(name,target,15_000_000,deadline);
    nested(&mut request,"contribution_configuration",|config|nested(config,"deliver_item",|method|{
        let mut matcher=crate::gateway::message::child(&method.descriptor(),"contribution_methods").unwrap();
        sequential(&mut matcher,"delivered_item_type",i64::from(kind));sequential(&mut matcher,"office",scene.office);
        put(method,"contribution_methods",P::List(vec![P::Message(matcher)]));
    }));
    let pilot=&scene.pilots[0];
    let result=crate::gateway::corporation_projects::tests::send_at(&scene.gateway,&request,pilot.ids.account,pilot.ids.character,pilot.application,at).await;
    assert_eq!(result.status_code,200,"{}",result.status_message);
    let rows=scene.db.query("SELECT project_id::text AS project_id FROM game.corporation_projects WHERE creator_id=$1 AND draft->>'name'=$2 ORDER BY project_id LIMIT 2",&[&pilot.ids.character,&name]).await.unwrap();assert_eq!(rows.len(),1);
    let id:String=rows[0].get("project_id");
    // Setup is outside the captured office subset, but no unexpected recipient
    // is tolerated: all current members receive Created; the foreign pilot does not.
    for (index,stream) in scene.streams.iter_mut().enumerate(){let mut count=0;while let Ok(frame)=stream.rx.try_recv(){let(_,message)=crate::gateway::tests::decode_notice(&frame);assert_eq!(message.descriptor().full_name(),"eve_public.goal.api.CreatedNotice");count+=1;}assert_eq!(count,usize::from(index!=3));}
    super::super::model::uuid(&id).unwrap()
}

#[tokio::test]
#[ignore="requires dedicated initialized SDE database, serialized Lua publication and external flock"]
async fn real_office_whole_batch_assets_roles_and_departure_capture(){
    const CHILD:&str="INFINITY_CORPORATION_PROJECTS_OFFICE_CHILD";
    if std::env::var_os(CHILD).is_none(){let status=capture::child("services::projects::tests::office::real_office_whole_batch_assets_roles_and_departure_capture").env(CHILD,"1").status().unwrap();assert!(status.success());return;}
    let mut scene=Scene::new().await;
    let result=crate::tests::catch_scenario(async{
        let at=infinity_core::time::filetime_from_unix_ms(1_798_761_600_000);
        let actor=scene.actor(1);let before=infinity_economy::wallets::balance(&scene.db,actor).await.unwrap();
        let(kind,group,category,bad_kind)={
            let mut kinds=scene.gateway.world.sde().types.iter().filter(|kind|kind.published==Some(true)&&kind.category_id==Some(infinity_core::consts::CATEGORY_MATERIAL)&&kind.volume.is_some_and(|value|value>0.0));
            let kind=kinds.next().unwrap();let(kind,group,category)=(kind.type_id,i64::from(kind.group_id.unwrap()),i64::from(kind.category_id.unwrap()));
            (kind,group,category,kinds.next().unwrap().type_id)
        };
        let first=create_delivery(&mut scene,&format!("office-first-{actor}"),kind,3,Some(at+FILETIME_DAY),at).await;
        let second=create_delivery(&mut scene,&format!("office-second-{actor}"),kind,4,None,at+FILETIME_SECOND).await;
        let at=at+2*FILETIME_SECOND;
        let case=governance::decided_kick(&mut scene,actor).await;
        let dissolution_goal=governance::earned_manual(&mut scene).await;
        let manager_before=infinity_economy::wallets::balance(&scene.db,scene.actor(0)).await.unwrap();
        let one=items::transfers::insert(&scene.db,kind,actor,scene.station,FLAG_HANGAR,1).await.unwrap();
        let two=items::transfers::insert(&scene.db,kind,actor,scene.station,FLAG_HANGAR,2).await.unwrap();
        let four=items::transfers::insert(&scene.db,kind,actor,scene.station,FLAG_HANGAR,4).await.unwrap();
        let bad=items::transfers::insert(&scene.db,bad_kind,actor,scene.station,FLAG_HANGAR,1).await.unwrap();
        let mut ancillary=Vec::new();for pilot in &mut scene.pilots{while let Ok((event,args))=pilot.notifications.try_recv(){ancillary.push((pilot.ids.character,event,args));}}
        let bind=M::tuple([M::Int(scene.office)]);let flag=M::Int(i64::from(FLAG_CORP_GOAL_DELIVERIES));let kwargs=M::dict([("flag",flag.clone())]);
        let denied_message=messages::MSG_CUSTOM_NOTIFY.to_owned();let denied_dict=vec![("notify".into(),M::unicode(messages::ITEM_NOT_AT_ORIGINAL_LOCATION))];
        let mut operations=Vec::new();
        let error_msg=messages::MSG_CANNOT_MOVE_TYPE_TO_GOAL_DELIVERIES.to_owned();
        let error_dict=vec![("containerName".into(),M::unicode(messages::projects::HANGAR_NAME)),("corpName".into(),M::unicode(format!("fixture-corporation-{}",scene.actor(0)))),("item".into(),M::Int(i64::from(bad_kind)))];
        let error_projection=json!([{"hex":hex(error_msg.as_bytes())},primitive(&M::Dict(error_dict.iter().map(|(key,value)|(M::str(key),value.clone())).collect()))]);
        operations.push(Rpc{id:"invalid-batch".into(),pilot:1,service:"invInventory",method:"MultiAdd",args:vec![M::list([M::Int(one),M::Int(bad)]),M::Int(scene.station)],kwargs:kwargs.clone(),bind:Some(bind.clone()),result:Err((error_msg,error_dict)),projection:error_projection,notices:vec![],items:vec![],at});
        for(method,id,args)in[("List","deposit-does-not-list",vec![flag.clone()]),("ListByFlags","deposit-does-not-list-flags",vec![M::list([flag.clone()])])]{
            operations.push(Rpc{id:id.into(),pilot:1,service:"invInventory",method,args,kwargs:M::Dict(vec![]),bind:Some(bind.clone()),result:Err((denied_message.clone(),denied_dict.clone())),projection:json!([{"hex":hex(denied_message.as_bytes())},primitive(&M::Dict(denied_dict.iter().map(|(key,value)|(M::str(key),value.clone())).collect()))]),notices:vec![],items:vec![],at});
        }
        let item_notice=|id:&str,item:i64,quantity:i64|{
            let old=M::Dict(vec![(M::Int(IX_LOCATION_ID),M::Int(scene.station)),(M::Int(IX_FLAG),M::Int(i64::from(FLAG_HANGAR))),(M::Int(IX_OWNER_ID),M::Int(actor))]);
            let item_row=row(item,kind,scene.corporation,scene.office,FLAG_CORP_GOAL_DELIVERIES,quantity,group,category);
            (id.into(),M::tuple([item_row,old.clone(),M::None]),json!([row_json(item,kind,scene.corporation,scene.office,FLAG_CORP_GOAL_DELIVERIES,quantity,group,category),primitive(&old),null]))
        };
        operations.push(Rpc{id:"add".into(),pilot:1,service:"invInventory",method:"Add",args:vec![M::Int(two),M::Int(scene.station)],kwargs:kwargs.clone(),bind:Some(bind.clone()),result:Ok(M::Int(two)),projection:json!(two),notices:project_notices(&scene,"add.first",&first,0,2,at,false),items:vec![item_notice("add.item",two,2)],at});
        let mut notices=project_notices(&scene,"multi.first",&first,2,3,at,true);notices.extend(project_notices(&scene,"multi.second",&second,0,4,at,true));
        operations.push(Rpc{id:"multi".into(),pilot:1,service:"invInventory",method:"MultiAdd",args:vec![M::list([M::Int(one),M::Int(four)]),M::Int(scene.station)],kwargs,bind:Some(bind.clone()),result:Ok(M::None),projection:Value::Null,notices,items:vec![item_notice("multi.item-one",one,1),item_notice("multi.item-four",four,4)],at});
        let rows=vec![(one,1),(two,2),(four,4)];
        let row_values:Vec<_>=rows.iter().map(|&(id,quantity)|row(id,kind,scene.corporation,scene.office,FLAG_CORP_GOAL_DELIVERIES,quantity,group,category)).collect();
        let row_projections:Vec<_>=rows.iter().map(|&(id,quantity)|row_json(id,kind,scene.corporation,scene.office,FLAG_CORP_GOAL_DELIVERIES,quantity,group,category)).collect();
        for(method,id,args)in[("List","list",vec![flag.clone()]),("ListByFlags","list-flags",vec![M::list([flag.clone()])])]{operations.push(Rpc{id:id.into(),pilot:0,service:"invInventory",method,args,kwargs:M::Dict(vec![]),bind:Some(bind.clone()),result:Ok(M::List(row_values.clone())),projection:json!(row_projections),notices:vec![],items:vec![],at});}
        let system=scene.gateway.world.sde().map.station(scene.station).unwrap().solar_system_id.unwrap();
        operations.push(Rpc{id:"asset-locations".into(),pilot:0,service:"corpmgr",method:"GetAssetInventory",args:vec![M::Int(scene.corporation),M::str("offices")],kwargs:M::Dict(vec![]),bind:None,result:Ok(M::list([infinity_service::values::keyval([("locationID",M::Int(scene.station)),("solarsystemID",M::Int(system)),("itemCount",M::Int(3))])])),projection:json!([{"locationID":scene.station,"solarsystemID":system,"itemCount":3}]),notices:vec![],items:vec![],at});
        let detail=rows.iter().map(|&(id,quantity)|json!([id,kind,scene.corporation,scene.office,FLAG_CORP_GOAL_DELIVERIES,quantity,group,category,null])).collect::<Vec<_>>();
        operations.push(Rpc{id:"asset-detail".into(),pilot:0,service:"corpmgr",method:"GetAssetInventoryForLocation",args:vec![M::Int(scene.corporation),M::Int(scene.station),M::str("offices")],kwargs:M::Dict(vec![]),bind:None,result:Ok(infinity_service::values::crowset(&infinity_service::values::item_descriptor(),row_values)),projection:json!({"header":["itemID","typeID","ownerID","locationID","flagID","quantity","groupID","categoryID","customInfo"],"rows":detail}),notices:vec![],items:vec![],at});
        let denied_reads:Vec<_>=operations.drain(1..3).collect();
        operations.extend(denied_reads);
        let redeemed=|goal:&[u8;16],units:u64,id:&str|{
            let mut message=named("eve_public.corporationgoal.api.RedeemedNotice");
            identifier(&mut message,"goal",goal);put(&mut message,"quantity",P::U64(units));
            Notice{id:id.into(),message,actor,recipients:vec![actor],client:json!([{"uuid":hex(goal)},units])}
        };
        operations.push(governance::vote_kick(&scene,case,vec![redeemed(&first,3,"departure.first"),redeemed(&second,4,"departure.second")]));
        operations.extend(governance::dissolution(&scene,&dissolution_goal));
        let lower=infinity_core::time::filetime_now();let upper=lower+20*FILETIME_SECOND;
        let mut records:Vec<_>=operations.iter().flat_map(|op|op.records(&scene)).collect();
        for pilot in [0,1]{let id=format!("bind-{pilot}");let oid=format!("N={}:1",scene.pilots[pilot].client.cfg.server.node_id);
            records.push(expected(&format!("{id}.request"),"marshal_request","invbroker.GetInventoryFromId","actual office binding before any bound RPC",scene.actor(pilot),&[],json!({"call":[[scene.office],{}],"bound":false,"bind":null}),json!({})));
            let mut response=expected(&format!("{id}.response"),"marshal_response","invbroker.GetInventoryFromId","fixture next_oid and fixed callback timeout",scene.actor(pilot),&[],json!({"callback":{"oid":{"hex":hex(oid.as_bytes())},"refID":{"$predicate":"callback.refID","min":lower,"max":upper},"service":"invInventory","bind":[scene.office]}}),json!({}));response["request_id"]=json!(format!("{id}.request"));records.push(response);
        }
        let mut capture=Capture::freeze("office","fixture physical item IDs/types/quantities, project deadlines, roles and integer-cent rights",records);
        for(recipient,event,args)in ancillary{capture.ancillary(scene.actor(0),recipient,&event,args);}
        tokio::time::timeout(std::time::Duration::from_secs(20),async{
            for pilot in [0,1]{let id=format!("bind-{pilot}");let args=[M::Int(scene.office)];let kwargs=M::Dict(vec![]);let actor=scene.actor(pilot);capture.marshal_request(&format!("{id}.request"),"invbroker.GetInventoryFromId",actor,&args,&kwargs,None);
                let call=Call{request:None,service:"invbroker",method:"GetInventoryFromId",args:&args,kwargs:&kwargs,bound:false,bind_params:None};let result=crate::services::dispatch(&mut scene.pilots[pilot].client,&call).await;
                capture.received_result(&format!("{id}.response"),"invbroker.GetInventoryFromId",actor,&result);let actual=result.unwrap();
                let M::Callback(bytes)=&actual else{panic!("actual binding must be callback")};let reference=marshal::loads(bytes.as_bytes().unwrap()).unwrap();let values=reference.items().unwrap();assert_eq!(values.len(),2);let oid=format!("N={}:1",scene.pilots[pilot].client.cfg.server.node_id);assert_eq!(values[0],M::str(&oid));assert!((lower..=upper).contains(&values[1].as_int().unwrap()));let(service,params)=scene.pilots[pilot].client.bound.get(&oid).unwrap();assert_eq!((service.as_str(),params),("invInventory",&bind));capture.binding_response(&format!("{id}.response"),&format!("{id}.request"),actor,&actual,&oid,service,params);
            }
            for op in &operations{rpc(&mut scene,&mut capture,op).await;if op.id=="invalid-batch"{for id in [one,two,four,bad]{let row=items::loading::load_items(&scene.db,ItemQuery::Id(id)).await.unwrap().pop().unwrap();assert_eq!((row.owner_id,row.location_id,row.flag_id),(actor,scene.station,FLAG_HANGAR));}for goal in [first,second]{assert_eq!(infinity_storage::dao::projects::instances::get(&scene.db,&super::super::model::id_text(&goal)).await.unwrap().unwrap().progress,0);}}}
        }).await.expect("fixed callback refID oracle deadline");
        for(id,quantity)in rows{let stored=items::loading::load_items(&scene.db,ItemQuery::Id(id)).await.unwrap().pop().unwrap();assert_eq!((stored.type_id,stored.owner_id,stored.location_id,stored.flag_id,stored.quantity,stored.singleton),(kind,scene.corporation,scene.office,FLAG_CORP_GOAL_DELIVERIES,quantity,false));}
        assert_eq!(items::loading::load_items(&scene.db,ItemQuery::Id(bad)).await.unwrap()[0].owner_id,actor);
        assert_eq!(infinity_economy::wallets::balance(&scene.db,actor).await.unwrap(),before.checked_add(IskAmount::from_cents(10).unwrap()).unwrap());
        let current:i64=scene.db.query_one("SELECT corporation_id FROM game.characters WHERE character_id=$1",&[&actor]).await.unwrap().get("corporation_id");
        assert_ne!(current,scene.corporation,"earned cash settles at the real authorized membership boundary");
        for goal in [first,second]{
            for right in infinity_storage::dao::projects::participants::entitlements(&scene.db,&super::super::model::id_text(&goal),actor).await.unwrap(){
                assert_eq!(right.earned,right.paid,"departure cannot strand inaccessible unpaid rights");
            }
        }
        assert!(infinity_storage::dao::corporations::sanctions::get(&scene.db,case).await.unwrap().unwrap().acted_upon);
        assert!(scene.db.query_one("SELECT deleted FROM game.corporations WHERE corporation_id=$1",&[&scene.corporation]).await.unwrap().get::<_,bool>("deleted"));
        assert_eq!(infinity_economy::wallets::balance(&scene.db,scene.actor(0)).await.unwrap(),manager_before.checked_add(IskAmount::from_cents(3).unwrap()).unwrap());
        assert_eq!(infinity_economy::wallets::corp_balance(&scene.db,scene.corporation,scene.funding_key).await.unwrap(),IskAmount::from_cents(99_987).unwrap());
        let id=super::super::model::id_text(&dissolution_goal);let project=infinity_storage::dao::projects::instances::get(&scene.db,&id).await.unwrap().unwrap();assert_eq!((project.status.as_str(),project.progress),("closed",2));
        let pools=infinity_storage::dao::projects::pools::for_project(&scene.db,&id).await.unwrap();assert_eq!(pools.len(),1);
        assert_eq!((pools[0].reserved,pools[0].allocated,pools[0].paid,pools[0].refunded),(IskAmount::from_cents(15).unwrap(),IskAmount::from_cents(3).unwrap(),IskAmount::from_cents(3).unwrap(),IskAmount::from_cents(12).unwrap()));
        capture.finish();
    }).await;
    scene.cleanup().await;if let Err(panic)=result{std::panic::resume_unwind(panic);}
}
