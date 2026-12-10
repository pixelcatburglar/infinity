//! Discovery, exact quotes, full snapshots and real participation refusal paths.
//! All expected fields are authored before dispatch; strangers remain subscribed
//! while notices are checked, so an unexpected private delivery is a failure.
use super::*;
use super::oracle::Project;
use futures_util::FutureExt;

pub(super) fn project(scene:&Scene,id:u8,label:&str,at:i64)->Project{
    Project{id:[id;16],name:format!("freelance-{label}-{}",scene.actor(0)),configuration:configuration("MineOre"),
        created:at,deadline:at+FILETIME_DAY,target:10,max_participants:1000,minimum_age:None,acl:None,
        broadcast:Vec::new(),base_fee:100_000,broadcasting_fee:0}
}
pub(super) fn refusal(id:&str,request:DynamicMessage,pilot:usize,at:i64,selected:&str,native:&str,kwargs:Value,exception:&str)->Operation{
    let mut payload=response(&request);nested(&mut payload,selected,|_|{});
    Operation{id:id.into(),request,pilot,at,status:409,status_message:"FreelanceProjectRefused".into(),allocation:None,response:Some(payload),
        client:client(native,kwargs,json!({"exception":exception})),notices:Vec::new()}
}
fn projects(id:&str,method:&str,native:&str,pilot:usize,at:i64,ids:&[[u8;16]])->Operation{
    let request=project_request(method,None);let mut payload=response(&request);
    let projects=ids.iter().map(|id|{let mut value=named("eve_public.freelance.project.Identifier");put(&mut value,"uuid",P::Bytes(id.to_vec().into()));P::Message(value)}).collect();
    put(&mut payload,"projects",P::List(projects));
    ok(id,request,pilot,at,payload,client(native,json!({}),json!(ids.iter().map(uuid).collect::<Vec<_>>())))
}
fn limits(at:i64)->Vec<Operation>{
    let request=project_request("GetCreationPrices",None);let mut payload=response(&request);
    nested(&mut payload,"prices",|prices|{nested(prices,"base_fee_per_day",|v|currency(v,100_000,0));nested(prices,"broadcasting_fee_per_day_per_location",|v|currency(v,10_000,0));});
    let prices=ok("prices",request,0,at,payload,client("get_creation_prices",json!({}),json!({"base_fee_per_day":float(100000.0),"broadcasting_fee_per_day_per_location":float(10000.0)})));
    let request=project_request("GetCreationLimits",None);let mut payload=response(&request);
    for(field,value)in[("max_active_projects_per_corporation",100),("max_active_projects_broadcast_per_system",1000),("max_character_age_days",36500),("max_broadcasting_locations_per_project",20),("max_committed_participants_per_project",1000)]{put(&mut payload,field,P::U32(value));}
    put(&mut payload,"max_contribution_multiplier",P::F64(2.0));nested(&mut payload,"max_project_duration",|duration|put(duration,"seconds",P::I64(31_536_000)));
    let limits=ok("limits",request,0,at,payload,client("get_creation_limits",json!({}),json!({"_max_active_projects_per_corporation":100,"_max_active_projects_broadcast_per_system":1000,"_max_character_age_days":36500,"_max_broadcasting_locations_per_project":20,"_max_committed_participants_per_project":1000,"_max_contribution_multiplier":float(2.0),"_max_project_duration":31536000})));
    let request=project_request("GetCommitLimits",None);let mut payload=response(&request);put(&mut payload,"max_committed_participants_per_project",P::U32(1000));
    vec![prices,limits,ok("commit-limit",request,3,at,payload,client("get_commit_limit",json!({}),json!(1000)))]
}
#[tokio::test]
#[ignore = "requires dedicated initialized SDE database, serialized Lua publication and external flock"]
async fn real_freelance_queries_definitions_discovery_and_participation_capture(){
    const EXACT:&str="services::projects::tests::freelance::queries_participation::real_freelance_queries_definitions_discovery_and_participation_capture";
    if !child(EXACT){return;}
    let mut scene=Scene::freelance().await;
    let outcome=std::panic::AssertUnwindSafe(async{
        let at=now();let mut public=project(&scene,0x51,"discovery",at);
        let system=scene.gateway.world.sde().map.station(scene.station).unwrap().solar_system_id.unwrap();
        public.broadcast=vec![system];public.broadcasting_fee=10_000;public.max_participants=1;
        let mut operations=limits(at);
        operations.extend(definitions::operations(&scene,at));
        operations.push(public.create(&scene,"create-public"));
        let mut retry=public.create(&scene,"identical-create-retry");retry.allocation=None;retry.notices.clear();operations.push(retry);
        operations.push(public.get(&scene,"get-public",3,false,1,0,0,0,0,0,0,0,None));
        operations.push(public.get(&scene,"get-manager",0,true,1,0,0,0,0,0,0,0,None));
        let denied_request=project_request("GetForManager",Some(&public.id));
        let denied_response=response(&denied_request);
        operations.push(Operation{id:"foreign-manager-refusal".into(),request:denied_request,pilot:3,at,status:403,status_message:"FORBIDDEN".into(),allocation:None,response:Some(denied_response),client:client("get_managed_project",json!({"project_id":uuid(&public.id)}),json!({"exception":"GenericProjectForbiddenError"})),notices:Vec::new()});
        let mut broadcast=project_request("GetAllBroadcasted",None);let mut system_id=named("eve_public.solarsystem.Identifier");put(&mut system_id,"sequential",P::U64(system.try_into().unwrap()));
        put(&mut broadcast,"solar_systems",P::List(vec![P::Message(system_id)]));let mut payload=response(&broadcast);
        let mut group=crate::gateway::message::child(&payload.descriptor(),"broadcasted").unwrap();sequential(&mut group,"solar_system",system);
        let mut id=named("eve_public.freelance.project.Identifier");put(&mut id,"uuid",P::Bytes(public.id.to_vec().into()));put(&mut group,"projects",P::List(vec![P::Message(id)]));put(&mut payload,"broadcasted",P::List(vec![P::Message(group)]));
        operations.push(ok("broadcast",broadcast,3,at,payload,client("get_broadcasted",json!({"solar_system_ids":[system]}),json!({(system.to_string()):[uuid(&public.id)]}))));
        let mut by_corp=projects("corporation-discovery","GetAllActiveForCorporation","get_by_corporation",3,at,&[public.id]);sequential(&mut by_corp.request,"corporation",scene.corporation);by_corp.client["kwargs"]=json!({"corporation_id":scene.corporation});operations.push(by_corp);
        operations.push(projects("managed","GetAllActive","get_all_managed",0,at,&[public.id]));
        operations.push(projects("not-foreign-managed","GetAllActive","get_all_managed",3,at,&[]));
        let mut commit=mutation(&scene,"commit","Commit","commit",&public.id,3,at,"committed");commit.notices.push(added(&scene,"commit.added",&public.id,3,1,1,&[3]));operations.push(commit);
        operations.push(projects("committed","GetAllCommitted","get_committed",3,at,&[public.id]));
        operations.push(refusal("participant-full",project_request("Commit",Some(&public.id)),1,at,"max_committed_participants_per_project","commit",json!({"project_id":uuid(&public.id)}),"MaxCommittedParticipantsPerProjectError"));
        let mut participants=project_request("GetParticipationDetails",Some(&public.id));page(&mut participants,25);let mut payload=response(&participants);
        let mut participant=crate::gateway::message::child(&payload.descriptor(),"participants").unwrap();sequential(&mut participant,"character",scene.actor(3));put(&mut participant,"state",P::EnumNumber(1));put(&mut payload,"participants",P::List(vec![P::Message(participant)]));nested(&mut payload,"next_page",|_|{});
        operations.push(ok("participants",participants,0,at,payload,client("get_participants",json!({"project_id":uuid(&public.id),"page_token":""}),json!(["",{(scene.actor(3).to_string()):{"contribution":0,"participation_state":1}}]))));
        let mut resign=mutation(&scene,"resign","Resign","resign",&public.id,3,at,"resigned");resign.notices.push(removed(&scene,"resign.removed",&public.id,3,0,&[3]));operations.push(resign);
        let mut rejoin=mutation(&scene,"rejoin","Commit","commit",&public.id,3,at,"committed");rejoin.notices.push(added(&scene,"rejoin.added",&public.id,3,1,1,&[3]));operations.push(rejoin);
        let mut kick=mutation(&scene,"kick","Kick","kick",&public.id,0,at,"kicked");sequential(&mut kick.request,"participant",scene.actor(3));kick.client["kwargs"]=json!({"character_id":scene.actor(3),"project_id":uuid(&public.id)});
        let mut kicked=notice(&scene,"kick.private","ParticipantKicked",&public.id,0,vec![scene.actor(3)],json!([uuid(&public.id),scene.actor(3)]));sequential(&mut kicked.message,"participant",scene.actor(3));kick.notices=vec![kicked,removed(&scene,"kick.removed",&public.id,0,0,&[3])];operations.push(kick);
        let mut age=project(&scene,0x52,"birth-age",at);age.minimum_age=Some(1);operations.push(age.create(&scene,"create-age"));
        let mut age_refusal=refusal("birth-age-refusal",project_request("Commit",Some(&age.id)),3,at,"invalid_character_age","commit",json!({"project_id":uuid(&age.id)}),"InvalidCharacterAgeError");
        nested(age_refusal.response.as_mut().unwrap(),"invalid_character_age",|error|nested(error,"character_age_restriction",|value|{put(value,"min_age",P::U64(1));put(value,"no_max_age",P::Bool(true));}));operations.push(age_refusal);
        let mut stale=public.create(&scene,"stale-quote");stale.allocation=None;stale.notices.clear();stale.status=409;stale.status_message="FreelanceProjectRefused".into();let mut payload=response(&stale.request);nested(&mut payload,"outdated_project_cost",|_|{});stale.response=Some(payload);nested(&mut stale.request,"expected_cost",|value|{for field in["base_fee","broadcasting_fee","reward_deposit","total_cost"]{nested(value,field,|v|currency(v,0,0));}});stale.client["result"]=json!({"exception":"OutdatedProjectCostError"});for field in["base_fee","broadcasting_fee","reward_deposit","total_cost"]{stale.client["kwargs"]["project_draft"]["$draft"]["expected_cost"]["$creation_cost"][field]=json!(0);}operations.push(stale);
        let mut outdated=public.create(&scene,"stale-definition");outdated.allocation=None;outdated.notices.clear();outdated.status=409;outdated.status_message="FreelanceProjectRefused".into();
        nested(&mut outdated.request,"configuration",|configuration|{let mut value=super::configuration("MineOre");nested(&mut value,"version",|version|put(version,"major",P::U32(2)));*configuration=value;});
        let stale_configuration=outdated.request.get_field_by_name("configuration").unwrap();outdated.client["kwargs"]["project_draft"]["$draft"]["contribution_method_configuration"]=json!({"$configuration_hex":hex(&stale_configuration.as_message().unwrap().encode_to_vec())});
        let mut payload=response(&outdated.request);nested(&mut payload,"outdated_contribution_methods",|_|{});outdated.response=Some(payload);outdated.client["result"]=json!({"exception":"OutdatedMethodError"});operations.push(outdated);
        for (index,method) in ["Manual","CaptureFWComplex","DefendFWComplex"].iter().enumerate(){
            let mut disabled=project(&scene,0x58+u8::try_from(index).unwrap(),method,at);disabled.configuration=super::configuration(method);
            let mut operation=disabled.create(&scene,&format!("unpublished-{method}"));operation.allocation=None;operation.notices.clear();operation.status=501;operation.status_message="ContributionMethodUnavailable".into();
            let mut payload=response(&operation.request);put(&mut payload,"unspecified_error",P::Bool(true));operation.response=Some(payload);operation.client["result"]=json!({"exception":"GenericProjectError"});operations.push(operation);
        }
        for index in 0..4_u8{
            let capacity=project(&scene,0x54+index,&format!("personal-capacity-{index}"),at);let create_id=format!("capacity-create-{index}");operations.push(capacity.create(&scene,&create_id));
            let id=format!("capacity-commit-{index}");
            if index<3{let mut commit=mutation(&scene,&id,"Commit","commit",&capacity.id,3,at,"committed");commit.notices.push(added(&scene,&format!("{id}.added"),&capacity.id,3,1,1,&[3]));operations.push(commit);}
            else{operations.push(refusal(&id,project_request("Commit",Some(&capacity.id)),3,at,"max_projects_committed_per_participant","commit",json!({"project_id":uuid(&capacity.id)}),"MaxProjectsCommittedPerParticipantError"));}
        }
        let mut unredeemed=project_request("GetAllUnredeemed",None);page(&mut unredeemed,25);let mut payload=response(&unredeemed);nested(&mut payload,"next_page",|_|{});
        operations.push(ok("unredeemed-empty",unredeemed,3,at,payload,client("get_unredeemed",json!({"page_token":""}),json!(["",[]]))));
        let start=infinity_core::time::unix_seconds_from_filetime(at)-86400;let mut inactive=project_request("GetAllInactive",None);
        nested(&mut inactive,"start_time",|value|put(value,"seconds",P::I64(start)));nested(&mut inactive,"duration",|value|put(value,"seconds",P::I64(86400)));page(&mut inactive,25);let mut payload=response(&inactive);nested(&mut payload,"next_page",|_|{});
        operations.push(ok("inactive-empty",inactive,0,at,payload,client("get_inactive",json!({"start_time":start,"duration":86400,"page_token":""}),json!(["",[]]))));
        let mut capture=freeze(&scene,"freelance-queries",&operations,Vec::new());let mut ids=BTreeMap::new();
        for operation in &operations{send(&mut scene,&mut capture,operation,&mut ids).await;}
        assert_eq!(infinity_economy::wallets::corp_balance(&scene.db,scene.corporation,scene.funding_key).await.unwrap(),
            infinity_core::isk::IskAmount::from_cents(100_000_000_000-61_000_090).unwrap(),"six actual reserves plus nonrefundable fees; retries/refusals debit nothing");
        capture.finish();
    }).catch_unwind().await;
    scene.cleanup().await;if let Err(error)=outcome{std::panic::resume_unwind(error);}
}
