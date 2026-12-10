//! External natural mining COMMIT in the terminal prepare/admission gap.
//! The barrier schedules real custody mining, never supplies source events or
//! expected progress. ACL deletion is real ownerGroupManager business dispatch.
use super::*;
use super::queries_participation::project;
use super::super::{gameplay::Mining,scheduling::Barrier,office};
use futures_util::FutureExt;
use infinity_core::{consts::{FLAG_CARGO,IX_STACK_SIZE},isk::IskAmount};
use marshal::Value as M;

async fn acl(scene:&mut Scene,method:&str,args:&[M])->M{
    let kwargs=M::Dict(Vec::new());let call=infinity_service::call::Call{request:None,service:"ownerGroupManager",method,args,kwargs:&kwargs,bound:false,bind_params:None};
    crate::services::dispatch(&mut scene.pilots[0].client,&call).await.unwrap()
}
fn private(scene:&Scene,id:&str,suffix:&str,project:&[u8;16],pilot:usize,progress:Option<u64>)->Notice{
    let mut value=notice(scene,id,suffix,project,pilot,vec![scene.actor(pilot)],match progress{Some(progress)=>json!([uuid(project),scene.actor(pilot),progress]),None=>json!([uuid(project),scene.actor(pilot)])});
    sequential(&mut value.message,"participant",scene.actor(pilot));
    if let Some(progress)=progress{put(&mut value.message,"total_participant_progress",P::U64(progress));}value
}
#[tokio::test]
#[ignore = "requires dedicated initialized SDE database, serialized Lua publication and external flock"]
async fn real_external_contribution_claim_acl_and_terminal_capture(){
    const EXACT:&str="services::projects::tests::freelance::sources_terminal::real_external_contribution_claim_acl_and_terminal_capture";
    if !child(EXACT){return;}
    let mut scene=Scene::freelance().await;
    let mining=Mining::allocate(&scene,3).await;
    // A legitimate initial cargo stack keeps the ordinary merge notice's item
    // identity literal; only the two naturally mined units earn project rights.
    let ore_item=infinity_storage::dao::items::transfers::insert(&scene.db,mining.ore,scene.actor(3),mining.hull.ship,FLAG_CARGO,1).await.unwrap();
    mining.hull.admit(&scene).await;
    let outcome=std::panic::AssertUnwindSafe(async{
        let group=acl(&mut scene,"Create",&[M::unicode("Freelance access"),M::unicode("External participant")]).await.as_int().unwrap();
        let contributor=scene.actor(3);
        assert_eq!(acl(&mut scene,"AddMembers",&[M::Int(group),M::Dict(vec![(M::Int(contributor),M::Int(i64::from(infinity_social::access_groups::MEMBER)))])]).await,M::list([]));
        // Initialization happens before the captured project exists.
        for pilot in &mut scene.pilots{while pilot.notifications.try_recv().is_ok(){}}
        let at=now();let mut authored=project(&scene,0x61,"external-terminal",at);authored.acl=Some(group);
        let create=authored.create(&scene,"external-create");
        let mut stats=project_request("GetStats",None);let mut id=named("eve_public.freelance.project.Identifier");put(&mut id,"uuid",P::Bytes(authored.id.to_vec().into()));put(&mut stats,"projects",P::List(vec![P::Message(id)]));
        let stats_reply=response(&stats);
        let hidden_stats=ok("private-stats",stats,1,at,stats_reply,client("get_stats_request",json!({"project_ids":[uuid(&authored.id)]}),json!([{},[]])));
        let hidden_request=project_request("Get",Some(&authored.id));
        let hidden_response=response(&hidden_request);
        let hidden_get=Operation{id:"private-get".into(),request:hidden_request,pilot:1,at,status:404,status_message:"NOT_FOUND".into(),allocation:None,response:Some(hidden_response),client:client("get_project",json!({"project_id":uuid(&authored.id)}),json!({"exception":"GenericProjectNotFoundError"})),notices:Vec::new()};
        let privacy=vec![hidden_stats,hidden_get];
        let restricted=queries_participation::refusal("deleted-acl-commit",project_request("Commit",Some(&authored.id)),1,at,"restricted","commit",json!({"project_id":uuid(&authored.id)}),"GenericProjectUnauthorizedError");
        let mut commit=mutation(&scene,"external-commit","Commit","commit",&authored.id,3,at,"committed");commit.notices.push(added(&scene,"external.added",&authored.id,3,1,1,&[3]));
        let mut acl_notice=notice(&scene,"acl.deleted","AclDeleted",&authored.id,0,audience(&scene,&[3]),json!([uuid(&authored.id),group]));sequential(&mut acl_notice.message,"acl",group);
        let deletion=office::Rpc{id:"acl-delete".into(),pilot:0,service:"ownerGroupManager",method:"Delete",args:vec![M::Int(group)],kwargs:M::Dict(Vec::new()),bind:None,result:Ok(M::None),projection:Value::Null,notices:vec![acl_notice],items:Vec::new(),at};
        let mut close=mutation(&scene,"external-close","Close","close",&authored.id,0,at,"closed");
        let contributed=private(&scene,"external.contributed","ParticipantContributed",&authored.id,3,Some(2));
        let mut progressed=notice(&scene,"external.progressed","Progressed",&authored.id,3,audience(&scene,&[3]),json!([uuid(&authored.id),2,1]));put(&mut progressed.message,"total_project_progress",P::U64(2));put(&mut progressed.message,"total_contributors",P::U32(1));
        close.notices=vec![contributed,progressed,notice(&scene,"external.closed","Closed",&authored.id,0,audience(&scene,&[3]),json!([uuid(&authored.id)]))];
        let request=project_request("RedeemReward",Some(&authored.id));let mut claim=ok("external-claim",request.clone(),3,at,response(&request),client("redeem_rewards",json!({"project_id":uuid(&authored.id)}),Value::Null));claim.notices.push(private(&scene,"external.redeemed","ParticipantRewardRedeemed",&authored.id,3,None));
        let mut repeat=ok("external-repeat-claim",request.clone(),3,at,response(&request),client("redeem_rewards",json!({"project_id":uuid(&authored.id)}),Value::Null));repeat.notices.clear();
        let final_get=authored.get(&scene,"external-retained-get",3,false,2,2,1,1,1,1,2,0,Some(at));
        let operations=vec![create,commit,close,claim,repeat,final_get];
        let kind=scene.gateway.world.sde().types.get(mining.ore).unwrap();
        let item=json!({"header":["itemID","typeID","ownerID","locationID","flagID","quantity","groupID","categoryID","customInfo"],"rows":[[ore_item,mining.ore,contributor,mining.hull.ship,FLAG_CARGO,3,kind.group_id.unwrap(),kind.category_id.unwrap(),null]]});
        let changes=Value::Object([(IX_STACK_SIZE.to_string(),json!(1))].into_iter().collect());
        let item_record=expected("external.mining-item","marshal_notice","OnItemChange","pre-operation cargo one plus two natural accepted units",contributor,&[contributor],json!([item,changes,null]),json!({}));
        let mut extra=deletion.records(&scene);extra.push(item_record);extra.extend(privacy.iter().flat_map(|operation|operation.records(&scene)));extra.extend(restricted.records(&scene));
        let mut capture=freeze(&scene,"freelance-sources",&operations,extra);let mut ids=BTreeMap::new();
        send(&mut scene,&mut capture,&operations[0],&mut ids).await;
        for operation in &privacy{send(&mut scene,&mut capture,operation,&mut ids).await;}
        send(&mut scene,&mut capture,&operations[1],&mut ids).await;
        capture.marshal_request("acl-delete.request","ownerGroupManager.Delete",scene.actor(0),&deletion.args,&deletion.kwargs,None);
        let result=acl(&mut scene,"Delete",&deletion.args).await;assert_eq!(result,M::None);
        capture.marshal("acl-delete.response","marshal_response","ownerGroupManager.Delete",scene.actor(0),&[],&result);
        drain(&mut scene,&mut capture,&deletion.notices,&ids);drain_ancillary(&mut scene,&mut capture,0);
        send(&mut scene,&mut capture,&restricted,&mut ids).await;
        let project=crate::services::projects::model::id_text(ids[authored.id.as_slice()].as_slice().try_into().unwrap());
        let before=infinity_economy::wallets::balance(&scene.db,contributor).await.unwrap();
        let mut barrier=Barrier::install(&project);let mut close_request=operations[2].request.clone();replace_ids(&mut close_request,&ids);
        let pilot=&scene.pilots[0];capture.request("external-close.request",pilot.ids.character,&close_request);
        let reply={
            let close=crate::gateway::corporation_projects::tests::send_at(&scene.gateway,&close_request,pilot.ids.account,pilot.ids.character,pilot.application,at);
            let source=async{barrier.reached().await;let row=mining.commit(2).await;assert_eq!((row.quantity,row.quantity_wasted),(2,0));barrier.resume();};
            let(reply,())=tokio::join!(close,source);reply
        };
        capture.response("external-close.response",scene.actor(0),&close_request,&reply);assert_eq!((reply.status_code,reply.status_message.as_str()),(200,""));
        let expected=operations[2].response.as_ref().unwrap();let payload=reply.payload.as_ref().unwrap();assert_eq!(DynamicMessage::decode(expected.descriptor(),payload.value.as_slice()).unwrap(),*expected);
        drain(&mut scene,&mut capture,&operations[2].notices,&ids);drain_ancillary(&mut scene,&mut capture,3);
        let row=infinity_storage::dao::projects::instances::get(&scene.db,&project).await.unwrap().unwrap();assert_eq!((row.status.as_str(),row.progress),("closed",2));
        for operation in &operations[3..]{send(&mut scene,&mut capture,operation,&mut ids).await;}
        assert_eq!(infinity_economy::wallets::balance(&scene.db,contributor).await.unwrap(),before.checked_add(IskAmount::from_cents(3).unwrap()).unwrap());
        let pools=infinity_storage::dao::projects::pools::for_project(&scene.db,&project).await.unwrap();assert_eq!(pools.len(),1);
        assert_eq!((pools[0].reserved,pools[0].allocated,pools[0].paid,pools[0].refunded),(IskAmount::from_cents(15).unwrap(),IskAmount::from_cents(3).unwrap(),IskAmount::from_cents(3).unwrap(),IskAmount::from_cents(12).unwrap()));
        capture.finish();
        scene.db.execute("DELETE FROM game.access_group_logs WHERE group_id=$1",&[&group]).await.unwrap();
    }).catch_unwind().await;
    mining.cleanup().await;scene.cleanup().await;if let Err(error)=outcome{std::panic::resume_unwind(error);}
}
