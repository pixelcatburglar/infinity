//! Persistent station escrow across a real process restart, partial acceptance,
//! excess return and terminal failure. No escrow or progress rows are fabricated.
mod support;
use super::*;
use super::queries_participation::project;
use support::{delivery,status,inventory,changes};
use infinity_core::{consts::{FLAG_HANGAR,FLAG_CAPSULEER_DELIVERIES,IX_LOCATION_ID,IX_FLAG,IX_STACK_SIZE},isk::IskAmount};
use futures_util::FutureExt;
const EXACT:&str="services::projects::tests::freelance::station_delivery::real_station_escrow_partial_return_failure_and_restart_capture";
const CHILD:&str="INFINITY_FREELANCE_PROJECTS_CHILD";
const SEED:&str="INFINITY_FREELANCE_STATION_SEED";
const FIRST:[u8;16]=[0x72;16];
const SECOND:[u8;16]=[0x73;16];
const FAILED:[u8;16]=[0x74;16];
fn allocated(symbol:&str)->Value{json!({"$allocated":symbol})}
fn selectors(entries:&[(&str,&Value)])->Value{Value::Object(entries.iter().map(|(key,value)|((*key).into(),(*value).clone())).collect())}
fn delivery_notice(scene:&Scene,id:&str,delivery:&[u8;16],amounts:Option<(u64,u64)>)->Notice{
    let mut message=named(&format!("{DELIVERY}Contribution{}Notice",if amounts.is_some(){"Succeeded"}else{"Failed"}));
    let client=if let Some((contributed,remainder))=amounts{
        identifier(&mut message,"delivery",delivery);put(&mut message,"contributed",P::U64(contributed));put(&mut message,"remainder",P::U64(remainder));json!([uuid(delivery)])
    }else{identifier(&mut message,"identifier",delivery);json!({"exception":"AttributeError"})};
    Notice{id:id.into(),message,actor:scene.actor(3),recipients:vec![scene.actor(3)],client}
}
fn progress_notices(scene:&Scene,id:&str,project:&[u8;16],progress:u64,complete:bool)->Vec<Notice>{
    let actor=scene.actor(3);let mut personal=notice(scene,&format!("{id}.contributed"),"ParticipantContributed",project,3,vec![actor],json!([uuid(project),actor,progress]));sequential(&mut personal.message,"participant",actor);put(&mut personal.message,"total_participant_progress",P::U64(progress));
    let mut public=notice(scene,&format!("{id}.progressed"),"Progressed",project,3,audience(scene,&[3]),json!([uuid(project),progress,1]));put(&mut public.message,"total_project_progress",P::U64(progress));put(&mut public.message,"total_contributors",P::U32(1));
    let mut result=vec![personal,public];if complete{result.push(notice(scene,&format!("{id}.completed"),"Completed",project,3,audience(scene,&[3]),json!([uuid(project)])));}result
}
async fn seed(path:&std::path::Path){
    let mut scene=Scene::freelance().await;
    let outcome=std::panic::AssertUnwindSafe(async{
        let kind=scene.gateway.world.sde().types.iter().filter(|kind|kind.published==Some(true)&&scene.gateway.world.sde().is_tradable(kind.type_id)&&kind.category_id==Some(infinity_core::consts::CATEGORY_ASTEROID)).min_by_key(|kind|kind.type_id).unwrap().type_id;
        let actor=scene.actor(3);let mut sources=Vec::new();for quantity in [6,6,2]{sources.push(infinity_storage::dao::items::transfers::insert(&scene.db,kind,actor,scene.station,FLAG_HANGAR,quantity).await.unwrap());}
        let min:i64=scene.db.query_one("SELECT last_value FROM game.items_item_id_seq",&[]).await.unwrap().get("last_value");
        let at=now();let mut authored=project(&scene,0x71,"station-restart",at);authored.configuration=support::configuration(kind,scene.station);
        let mut expiry=project(&scene,0x75,"persisted-expiry",at-FILETIME_DAY-FILETIME_SECOND);expiry.deadline=at-FILETIME_SECOND;
        let create=authored.create(&scene,"station-create");let expired=expiry.create(&scene,"expiry-initial-create");
        let mut commit=mutation(&scene,"station-commit","Commit","commit",&authored.id,3,at,"committed");commit.notices.push(added(&scene,"station.added",&authored.id,3,1,1,&[3]));
        let submitted=delivery(&scene,&authored,"seed-deliver",FIRST,sources[0],6);
        let spec=allocations::selector("delivery_escrow_id","escrow-admission","seed-deliver.delivery",sources[0],actor,scene.station,kind,6,actor,FLAG_HANGAR,scene.station,min,min+1,None);
        let change=Value::Object([(IX_LOCATION_ID.to_string(),json!(scene.station)),(IX_FLAG.to_string(),json!(FLAG_HANGAR))].into_iter().collect());
        let item=inventory(&scene,"seed.escrow-item",actor,actor,json!(sources[0]),kind,6,actor,allocated("seed-deliver.escrow"),FLAG_HANGAR,change,selectors(&[("seed-deliver.escrow",&spec)]));
        let operations=vec![expired,create,commit,submitted];let mut capture=freeze(&scene,"freelance-station",&operations,vec![item]);let mut ids=BTreeMap::new();
        for operation in &operations[..3]{send(&mut scene,&mut capture,operation,&mut ids).await;}
        let(first,escrow)=support::send_delivery(&mut scene,&mut capture,&operations[3],&mut ids,&spec).await;
        let project=crate::services::projects::model::id_text(ids[authored.id.as_slice()].as_slice().try_into().unwrap());
        let expiry_id=crate::services::projects::model::id_text(ids[expiry.id.as_slice()].as_slice().try_into().unwrap());
        let evidence=capture.seed_handoff(json!({"at":at,"kind":kind,"sources":sources,"first_delivery":first,"first_escrow":escrow,"expiry_project":expiry_id,"expiry_deadline":expiry.deadline,"persisted_initial_phase":true}));
        (project,authored.name,evidence)
    }).catch_unwind().await;
    match outcome{Ok((project,name,evidence))=>scene.retain_for_restart(path,&project,&name,evidence),Err(error)=>{scene.cleanup().await;std::panic::resume_unwind(error);}}
}
#[tokio::test]
#[ignore = "requires dedicated initialized SDE database, serialized Lua publication and external flock"]
async fn real_station_escrow_partial_return_failure_and_restart_capture(){
    if std::env::var_os(CHILD).is_none(){
        let root=std::env::temp_dir().join(format!("freelance-station-{}-{}",std::process::id(),crate::handshake::random_u64()));std::fs::create_dir(&root).unwrap();let manifest=root.join("fixture.json");
        let mut first=capture::child(EXACT);first.env(CHILD,"1").env(SEED,&manifest).env_remove("INFINITY_PROJECTS_RESTART_INPUT");let status=first.status().unwrap();let exit=capture::seed_exit(&first,&status,&manifest);assert!(status.success());
        let status=capture::child(EXACT).env(CHILD,"1").env("INFINITY_PROJECTS_RESTART_INPUT",&manifest).env("INFINITY_FREELANCE_RESTART_EXIT",exit).env_remove(SEED).status().unwrap();
        std::fs::remove_dir_all(root).unwrap();assert!(status.success());return;
    }
    if let Some(path)=std::env::var_os(SEED){seed(std::path::Path::new(&path)).await;return;}
    let manifest:Value=serde_json::from_slice(&std::fs::read(std::env::var_os("INFINITY_PROJECTS_RESTART_INPUT").unwrap()).unwrap()).unwrap();
    let initial=&manifest["server_evidence"]["outcome"];assert_eq!(initial["old_deployment_removed"],true);
    let mut scene=Scene::freelance().await;
    let outcome=std::panic::AssertUnwindSafe(async{
        let at=initial["at"].as_i64().unwrap();let kind=i32::try_from(initial["kind"].as_i64().unwrap()).unwrap();let actor=scene.actor(3);
        let sources=initial["sources"].as_array().unwrap().iter().map(|id|id.as_i64().unwrap()).collect::<Vec<_>>();assert_eq!(sources.len(),3);
        let mut authored=project(&scene,0x71,"station-restart",at);authored.id=crate::services::projects::model::uuid(manifest["project"].as_str().unwrap()).unwrap();authored.name=manifest["name"].as_str().unwrap().into();authored.configuration=support::configuration(kind,scene.station);
        let first=crate::services::projects::model::uuid(initial["first_delivery"].as_str().unwrap()).unwrap();let first_escrow=initial["first_escrow"].as_i64().unwrap();
        let min:i64=scene.db.query_one("SELECT last_value FROM game.items_item_id_seq",&[]).await.unwrap().get("last_value");let max=min+3;
        let mut failed_project=project(&scene,0x76,"station-failure",now());failed_project.configuration=support::configuration(kind,scene.station);
        failed_project.base_fee=200_000;
        nested(&mut failed_project.configuration,"version",|version|put(version,"major",P::U32(2)));
        let create_failure=failed_project.create(&scene,"failure-create");let mut commit_failure=mutation(&scene,"failure-commit","Commit","commit",&failed_project.id,3,failed_project.created,"committed");commit_failure.notices.push(added(&scene,"failure.added",&failed_project.id,3,1,1,&[3]));
        let second=delivery(&scene,&authored,"second-deliver",SECOND,sources[1],6);let failed=delivery(&scene,&failed_project,"failed-deliver",FAILED,sources[2],2);
        let second_spec=allocations::selector("delivery_escrow_id","escrow-admission","second-deliver.delivery",sources[1],actor,scene.station,kind,6,actor,FLAG_HANGAR,scene.station,min,max,None);
        let failed_spec=allocations::selector("delivery_escrow_id","escrow-admission","failed-deliver.delivery",sources[2],actor,scene.station,kind,2,actor,FLAG_HANGAR,scene.station,min,max,None);
        let accepted_spec=allocations::selector("delivery_item_id","partial-acceptance","second-deliver.delivery",sources[1],actor,scene.station,kind,4,scene.corporation,FLAG_CAPSULEER_DELIVERIES,scene.station,min,max,Some("second-deliver.escrow"));
        let mut close=mutation(&scene,"failure-close","Close","close",&failed_project.id,0,failed_project.created,"closed");close.notices.push(notice(&scene,"failure.closed","Closed",&failed_project.id,0,audience(&scene,&[3]),json!([uuid(&failed_project.id)])));
        let mut operations=vec![status("restart-escrow-status",&authored.id,&first,at,"escrowed",None),create_failure,commit_failure,second,failed,close,
            status("first-status",&authored.id,&first,at,"succeeded",Some((6,0))),status("partial-status",&authored.id,&SECOND,at,"succeeded",Some((4,2))),status("failure-status",&failed_project.id,&FAILED,at,"failed",None)];
        let mut stats=project_request("GetStats",None);let mut id=named("eve_public.freelance.project.Identifier");put(&mut id,"uuid",P::Bytes(authored.id.to_vec().into()));put(&mut stats,"projects",P::List(vec![P::Message(id)]));
        let mut payload=response(&stats);let mut value=crate::gateway::message::child(&payload.descriptor(),"project_stats").unwrap();identifier(&mut value,"project",&authored.id);put(&mut value,"current_progress",P::U64(10));for field in ["committed_participants","total_participants","total_contributors"]{put(&mut value,field,P::U32(1));}put(&mut payload,"project_stats",P::List(vec![P::Message(value)]));
        let details=json!({"current_progress":10,"committed_participants":1,"total_participants":1,"total_contributors":1});
        let native_stats=Value::Object([(manifest["project"].as_str().unwrap().to_owned(),details)].into_iter().collect());
        operations.push(ok("authorized-final-stats",stats,3,at,payload,client("get_stats_request",json!({"project_ids":[uuid(&authored.id)]}),json!([native_stats,[]]))));
        let mut denied=status("private-delivery-status",&authored.id,&first,at,"escrowed",None);denied.pilot=1;denied.status=403;denied.status_message="FORBIDDEN".into();denied.response=Some(response(&denied.request));denied.client["result"]=json!({"exception":"StatusRequestError"});denied.client["delivery_result"]=json!({"status":0,"quantity_delivered":null,"quantity_returned":null});operations.push(denied);
        let mut upwell=delivery(&scene,&failed_project,"upwell-not-station",FAILED,sources[2],1);upwell.allocation=None;upwell.status=400;upwell.status_message="BAD_REQUEST".into();nested(&mut upwell.request,"delivery_location",|location|sequential(location,"structure",scene.station));let mut payload=response(&upwell.request);nested(&mut payload,"delivery_location_not_in_full_power",|_|{});upwell.response=Some(payload);upwell.client["kwargs"]["location_is_station"]=json!(false);upwell.client["result"]=json!({"exception":"InvalidStructureError"});operations.push(upwell);
        operations.push(definitions::retained_major_one(&scene,at));
        let prices=project_request("GetCreationPrices",None);let mut payload=response(&prices);nested(&mut payload,"prices",|value|{nested(value,"base_fee_per_day",|amount|currency(amount,200_000,0));nested(value,"broadcasting_fee_per_day_per_location",|amount|currency(amount,20_000,0));});
        operations.push(ok("current-v2-prices",prices,0,at,payload,client("get_creation_prices",json!({}),json!({"base_fee_per_day":float(200000.0),"broadcasting_fee_per_day_per_location":float(20000.0)}))));
        let mut overlarge=delivery(&scene,&authored,"overlarge-delivery",SECOND,sources[1],7);overlarge.allocation=None;overlarge.status=400;overlarge.status_message="BAD_REQUEST".into();
        let mut payload=response(&overlarge.request);nested(&mut payload,"quantity_too_high",|value|nested(value,"max_progress_per_contribution",|limit|put(limit,"max_quantity",P::U32(6))));overlarge.response=Some(payload);overlarge.client["result"]=Value::Null;
        let retained_get=authored.get(&scene,"retained-v1-project",3,false,1,0,1,1,0,1,0,0,None);
        let mut extra=Vec::new();
        extra.extend(overlarge.records(&scene));
        extra.extend(retained_get.records(&scene));
        for(id,item,quantity,symbol,spec)in[("second.escrow",sources[1],6,"second-deliver.escrow",&second_spec),("failure.escrow",sources[2],2,"failed-deliver.escrow",&failed_spec)]{
            extra.push(inventory(&scene,id,actor,actor,json!(item),kind,quantity,actor,allocated(symbol),FLAG_HANGAR,Value::Object([(IX_LOCATION_ID.to_string(),json!(scene.station)),(IX_FLAG.to_string(),json!(FLAG_HANGAR))].into_iter().collect()),selectors(&[(symbol,spec)])));
        }
        for recipient in [actor,scene.actor(0)]{extra.push(inventory(&scene,&format!("first.accepted.{recipient}"),actor,recipient,json!(sources[0]),kind,6,scene.corporation,json!(scene.station),FLAG_CAPSULEER_DELIVERIES,changes(json!(first_escrow),FLAG_HANGAR,actor),json!({})));}
        extra.push(inventory(&scene,"second.remainder",actor,actor,json!(sources[1]),kind,2,actor,allocated("second-deliver.escrow"),FLAG_HANGAR,Value::Object([(IX_STACK_SIZE.to_string(),json!(6))].into_iter().collect()),selectors(&[("second-deliver.escrow",&second_spec)])));
        for recipient in [actor,scene.actor(0)]{extra.push(inventory(&scene,&format!("second.accepted.{recipient}"),actor,recipient,allocated("second.accepted-item"),kind,4,scene.corporation,json!(scene.station),FLAG_CAPSULEER_DELIVERIES,changes(allocated("second-deliver.escrow"),FLAG_HANGAR,actor),selectors(&[("second.accepted-item",&accepted_spec),("second-deliver.escrow",&second_spec)])));}
        extra.push(inventory(&scene,"second.returned",actor,actor,json!(sources[1]),kind,2,actor,json!(scene.station),FLAG_HANGAR,changes(allocated("second-deliver.escrow"),FLAG_HANGAR,actor),selectors(&[("second-deliver.escrow",&second_spec)])));
        extra.push(inventory(&scene,"failure.returned",actor,actor,json!(sources[2]),kind,2,actor,json!(scene.station),FLAG_HANGAR,changes(allocated("failed-deliver.escrow"),FLAG_HANGAR,actor),selectors(&[("failed-deliver.escrow",&failed_spec)])));
        let mut first_notices=progress_notices(&scene,"first",&authored.id,6,false);first_notices.push(delivery_notice(&scene,"first.succeeded",&first,Some((6,0))));
        let mut second_notices=progress_notices(&scene,"second",&authored.id,10,true);second_notices.push(delivery_notice(&scene,"second.succeeded",&SECOND,Some((4,2))));let failure_notices=vec![delivery_notice(&scene,"failure.failed",&FAILED,None)];
        let expiry=crate::services::projects::model::uuid(initial["expiry_project"].as_str().unwrap()).unwrap();let expired=notice(&scene,"persisted.expired","Expired",&expiry,0,vec![scene.actor(0)],json!([uuid(&expiry)]));
        for notice in first_notices.iter().chain(&second_notices).chain(&failure_notices).chain(std::iter::once(&expired)){extra.push(expected(&notice.id,"protobuf_notice",notice.message.descriptor().full_name(),"independent accepted physical units or persisted initial deadline",notice.actor,&notice.recipients,projection(&notice.message),json!({"result":notice.client})));}
        let mut capture=freeze(&scene,"freelance-station",&operations,extra);let mut ids=BTreeMap::new();
        let resources=crate::services::projects::Resources::from_world(&scene.gateway.world).unwrap();
        crate::services::projects::terminal::advance(&resources,initial["expiry_project"].as_str().unwrap(),now()).await.unwrap();drain(&mut scene,&mut capture,&[expired],&ids);drain_ancillary(&mut scene,&mut capture,0);
        send(&mut scene,&mut capture,&retained_get,&mut ids).await;
        for operation in &operations[..3]{send(&mut scene,&mut capture,operation,&mut ids).await;}
        send(&mut scene,&mut capture,&overlarge,&mut ids).await;
        let(second_id,second_escrow)=support::send_delivery(&mut scene,&mut capture,&operations[3],&mut ids,&second_spec).await;
        let(failed_id,_)=support::send_delivery(&mut scene,&mut capture,&operations[4],&mut ids,&failed_spec).await;
        send(&mut scene,&mut capture,&operations[5],&mut ids).await;
        crate::services::projects::freelance::delivery_job::settle(&resources,initial["first_delivery"].as_str().unwrap()).await.unwrap();drain(&mut scene,&mut capture,&first_notices,&ids);drain_ancillary(&mut scene,&mut capture,3);
        crate::services::projects::freelance::delivery_job::settle(&resources,&second_id).await.unwrap();allocations::resolve(&scene,&mut capture,"second.accepted-item",&accepted_spec,&second_id,Some(second_escrow)).await;drain(&mut scene,&mut capture,&second_notices,&ids);drain_ancillary(&mut scene,&mut capture,3);
        crate::services::projects::freelance::delivery_job::settle(&resources,&failed_id).await.unwrap();drain(&mut scene,&mut capture,&failure_notices,&ids);drain_ancillary(&mut scene,&mut capture,3);
        for operation in &operations[6..]{send(&mut scene,&mut capture,operation,&mut ids).await;}
        // A repeated durable job is a true no-op: no quantity, receipt or notice repeats.
        crate::services::projects::freelance::delivery_job::settle(&resources,&second_id).await.unwrap();drain(&mut scene,&mut capture,&[],&ids);drain_ancillary(&mut scene,&mut capture,3);
        let rows=scene.db.query("SELECT owner_id,flag_id,sum(quantity)::bigint AS quantity FROM game.items WHERE type_id=$1 AND location_id=$2 AND owner_id=ANY($3) GROUP BY owner_id,flag_id ORDER BY owner_id,flag_id",&[&kind,&scene.station,&vec![actor,scene.corporation]]).await.unwrap();
        let totals=rows.iter().map(|row|((row.get::<_,i64>("owner_id"),row.get::<_,i32>("flag_id")),row.get::<_,i64>("quantity"))).collect::<BTreeMap<_,_>>();assert_eq!(totals.get(&(scene.corporation,FLAG_CAPSULEER_DELIVERIES)),Some(&10));assert_eq!(totals.get(&(actor,FLAG_HANGAR)),Some(&4));
        let pools=infinity_storage::dao::projects::pools::for_project(&scene.db,manifest["project"].as_str().unwrap()).await.unwrap();assert_eq!(pools.len(),1);assert_eq!((pools[0].reserved,pools[0].allocated,pools[0].paid,pools[0].refunded),(IskAmount::from_cents(15).unwrap(),IskAmount::from_cents(15).unwrap(),IskAmount::ZERO,IskAmount::ZERO));
        let failed_project_id=crate::services::projects::model::id_text(ids[failed_project.id.as_slice()].as_slice().try_into().unwrap());
        let pools=infinity_storage::dao::projects::pools::for_project(&scene.db,&failed_project_id).await.unwrap();assert_eq!(pools.len(),1);
        assert_eq!((pools[0].allocated,pools[0].paid,pools[0].refunded),(IskAmount::ZERO,IskAmount::ZERO,IskAmount::from_cents(15).unwrap()),"failed escrow earns nothing and principal is returned only once");
        capture.finish();
    }).catch_unwind().await;
    scene.cleanup().await;if let Err(error)=outcome{std::panic::resume_unwind(error);}
}
