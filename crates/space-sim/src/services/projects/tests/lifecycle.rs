//! Funded manual progress, retained claims, lifecycle history and private notices.
use super::*;
use infinity_core::{consts::{FILETIME_SECOND,FILETIME_DAY},isk::IskAmount};

const GOAL: [u8;16] = [0xa1;16];
const ASSET: [u8;16] = [0xb1;16];
const COMPLETE: [u8;16] = [0xa2;16];
const COMPLETE_ASSET: [u8;16] = [0xb2;16];
const ZERO: [u8;16] = [0xa3;16];
const EXPIRE: [u8;16] = [0xa4;16];
const EXPIRE_ASSET: [u8;16] = [0xb4;16];

pub(super) fn uuid(id: &[u8;16]) -> Value { json!({"uuid":hex(id)}) }
pub(super) fn client(method: &str, kwargs: Value, result: Value) -> Value { json!({"method":method,"kwargs":kwargs,"result":result}) }
pub(super) fn ok(id: &str,request: DynamicMessage,pilot: usize,at: i64,payload: DynamicMessage,client: Value) -> Operation {
    Operation { id:id.into(),request,pilot,at,status:200,status_message:String::new(),response:Some(payload),client,notices:Vec::new(),allocation:None }
}
fn refusal(id: &str, request: DynamicMessage,pilot: usize,at: i64,status: u32,method: &str,kwargs: Value,exception: &str) -> Operation {
    Operation {id:id.into(),request,pilot,at,status,status_message:match status {403=>"FORBIDDEN",404=>"NOT_FOUND",409=>"CONFLICT",_=>"BAD_REQUEST"}.into(),response:None,
        client:client(method,kwargs,json!({"exception":exception})),notices:Vec::new(),allocation:None}
}
pub(super) fn formatted(id: &[u8;16],asset: &[u8;16],name: &str,actor: i64,corp: i64,target: u64,current: u64,paid: bool,created: &str) -> Value {
    json!({"goal_id":uuid(id),"created":created,"name":name,"description":"Project consumer fixture",
        "state":1,"desired_progress":target,"current_progress":current,"creator":actor,
        "assigner_organization_type":1,"assigner_organization_id":corp,
        "assignee_organization_type":1,"assignee_organization_id":corp,
        "method_id":{"hex":hex(b"Manual")},"contribution_fields":{"protobuf":"eve_public.goal.ContributionConfiguration.ManualContributionConfiguration","value":{"fields":{},"present":[],"oneofs":{}}},"career_path":4,
        "finish_time":null,"due_time":null,"reward":if paid {json!({"amount_per_unit":{"ieee754":hex(&(15_000_000_f64 * 1e-9_f64).to_bits().to_be_bytes())},"asset_id":uuid(asset)})} else {Value::Null},
        "ui_annotations":{},"participation_limit":null,"coverage_limit":null,"multiplier":null})
}
pub(super) fn public(scene: &Scene) -> Vec<i64> { let mut ids = vec![scene.actor(0),scene.actor(1),scene.actor(2)]; ids.sort_unstable(); ids }
pub(super) fn notice(id: &str, suffix: &str, goal: &[u8;16],actor: i64,recipients: Vec<i64>,client: Value) -> Notice {
    let name = match suffix {"Expired"|"Redeemed"=>format!("eve_public.corporationgoal.api.{suffix}Notice"),"Contributed"=>"eve_public.goal.contribution.api.ContributedNotice".into(),_=>format!("eve_public.goal.api.{suffix}Notice")};
    let mut message = named(&name); identifier(&mut message,"goal",goal);
    Notice {id:id.into(),message,actor,recipients,client}
}
pub(super) fn create(scene: &Scene,id: &str,name: &str,goal: &[u8;16],asset: &[u8;16],target: u64,paid: bool,at: i64,created: &str) -> Operation {
    let request = manual(name,target,if paid {15_000_000} else {0},None);
    let mut payload = response(&request); identifier(&mut payload,"goal",goal);
    let display = formatted(goal,asset,name,scene.actor(0),scene.corporation,target,0,paid,created);
    let mut op = ok(id,request.clone(),0,at,payload,client("create_goal",json!({"name":name,"description":"Project consumer fixture","desired_progress":target,
        "method_id":"Manual","contribution_fields":{},"career_path":4,"payment":if paid {json!(0.015)} else {Value::Null}}),Value::Null));
    op.allocation = Some((*goal,*asset,paid));
    let mut message = named("eve_public.goal.api.CreatedNotice");
    identifier(&mut message,"id",goal);
    put(&mut message,"goal",P::Message(attributes(&request,scene.actor(0),scene.corporation,at,0,1,None,asset)));
    op.notices.push(Notice {id:format!("{id}.created"),message,actor:scene.actor(0),recipients:public(scene),client:json!([uuid(goal),display])});
    op
}
pub(super) fn manual_op(scene: &Scene,id: &str,goal: &[u8;16],old: u64,new: u64,at: i64,completed: bool) -> Operation {
    let mut request = goal_request("SetCurrentProgress",goal);
    put(&mut request,"current_progress",P::U64(old)); put(&mut request,"new_progress",P::U64(new));
    let mut op = ok(id,request.clone(),0,at,response(&request),client("set_manual_goal_progress",
        json!({"goal_id":uuid(goal),"current_progress":old,"updated_progress":new}),Value::Null));
    let mut contributed = notice(&format!("{id}.contributed"),"Contributed",goal,scene.actor(0),vec![scene.actor(0)],json!([uuid(goal),new-old,new]));
    timestamp(&mut contributed.message,"timestamp",at); sequential(&mut contributed.message,"contributor",scene.actor(0));
    put(&mut contributed.message,"previous_progress",P::U64(old)); put(&mut contributed.message,"current_progress",P::U64(new));
    let mut progressed = notice(&format!("{id}.progressed"),"Progressed",goal,scene.actor(0),public(scene),json!([uuid(goal),new]));
    put(&mut progressed.message,"current_progress",P::U64(new));
    op.notices.extend([contributed,progressed]);
    if completed { op.notices.push(notice(&format!("{id}.completed"),"Completed",goal,scene.actor(0),public(scene),json!([uuid(goal)]))); }
    op
}
pub(super) fn redeem(scene: &Scene,id: &str,goal: &[u8;16],units: u64,at: i64) -> Operation {
    let request = corp_request("RedeemMyRewards",goal);
    let mut op = ok(id,request.clone(),0,at,response(&request),client("redeem_reward",json!({"goal_id":uuid(goal)}),Value::Null));
    if units != 0 {
        let mut redeemed = notice(&format!("{id}.redeemed"),"Redeemed",goal,scene.actor(0),vec![scene.actor(0)],json!([uuid(goal),units]));
        put(&mut redeemed.message,"quantity",P::U64(units)); op.notices.push(redeemed);
    }
    op
}
fn page_op(id: &str,operation: &str,method: &str,goals: &[[u8;16]],at: i64) -> Operation {
    let mut request = named(&format!("eve_public.corporationgoal.api.{operation}Request")); page(&mut request,25);
    let mut payload = response(&request);
    let field = if operation == "GetMineWithRewards" {"identifiers"} else {"goal_ids"};
    let values = goals.iter().map(|id| { let mut value = crate::gateway::message::child(&payload.descriptor(),field).unwrap(); put(&mut value,"uuid",P::Bytes(id.to_vec().into())); P::Message(value) }).collect();
    put(&mut payload,field,P::List(values)); nested(&mut payload,"next_page",|page| put(page,"token",P::String(String::new())));
    ok(id,request,0,at,payload,client(method,json!({"size":25,"token":""}),json!(["",goals.iter().map(uuid).collect::<Vec<_>>() ])))
}

async fn seed_restart(path:&std::path::Path){
    let mut scene=Scene::new().await;
    let mut retained=None;
    let result=crate::tests::catch_scenario(async{
        const GOAL:[u8;16]=[0xc1;16];const ASSET:[u8;16]=[0xd1;16];
        let at=infinity_core::time::filetime_from_unix_ms(1_798_675_200_000);
        let name=format!("retained-earned-{}",scene.actor(0));
        let before=infinity_economy::wallets::balance(&scene.db,scene.actor(0)).await.unwrap();
        let operations=[create(&scene,"seed-create",&name,&GOAL,&ASSET,2,true,at,"2026-12-31T00:00:00"),manual_op(&scene,"seed-progress",&GOAL,0,2,at,true)];
        let mut records=operations.iter().flat_map(|operation|operation.records(&scene)).collect::<Vec<_>>();
        for row in &mut records{symbolic(row,&[(GOAL,"seed-create.goal"),(ASSET,"seed-create.asset")]);}
        let mut evidence=Capture::freeze("lifecycle","server-only restart seed: authored v1 target2/rate0.015, complete real gateway replies and recipient union",records);
        let mut ids=BTreeMap::new();for operation in &operations{send(&mut scene,&mut evidence,operation,&mut ids).await;}
        let id=super::super::model::id_text(ids.get(GOAL.as_slice()).unwrap().as_slice().try_into().unwrap());
        let advanced=super::super::terminal::advance(&super::super::Resources::from_world(&scene.gateway.world).unwrap(),&id,at).await;
        let advance_result=format!("{advanced:?}");advanced.unwrap();drain(&mut scene,&mut evidence,&[],&ids);drain_ancillary(&mut scene,&mut evidence,0);
        let pools=infinity_storage::dao::projects::pools::for_project(&scene.db,&id).await.unwrap();assert_eq!(pools.len(),1);let pool=&pools[0];
        assert_eq!((pool.reserved,pool.allocated,pool.paid,pool.refunded),(IskAmount::from_cents(3).unwrap(),IskAmount::from_cents(3).unwrap(),IskAmount::ZERO,IskAmount::ZERO));
        let rights=infinity_storage::dao::projects::participants::entitlements(&scene.db,&id,scene.actor(0)).await.unwrap();assert_eq!(rights.len(),1);
        assert_eq!((rights[0].earned,rights[0].paid,rights[0].redeemed_units),(IskAmount::from_cents(3).unwrap(),IskAmount::ZERO,0));
        let project=infinity_storage::dao::projects::instances::get(&scene.db,&id).await.unwrap().unwrap();
        assert_eq!((project.version.as_str(),project.status.as_str(),project.progress),("1","completed",2));
        assert_eq!(infinity_economy::wallets::balance(&scene.db,scene.actor(0)).await.unwrap(),before);
        assert_eq!(infinity_economy::wallets::corp_balance(&scene.db,scene.corporation,scene.funding_key).await.unwrap(),IskAmount::from_cents(99_997).unwrap());
        let state:String=scene.db.query_one("SELECT json_build_object('project',(SELECT row_to_json(p) FROM game.corporation_projects p WHERE project_id=$1::text::uuid),'pools',(SELECT json_agg(row_to_json(p) ORDER BY pool_index) FROM game.corporation_project_pools p WHERE project_id=$1::text::uuid),'participants',(SELECT json_agg(row_to_json(p) ORDER BY character_id) FROM game.corporation_project_participants p WHERE project_id=$1::text::uuid),'entitlements',(SELECT json_agg(row_to_json(p) ORDER BY pool_index,character_id) FROM game.corporation_project_entitlements p WHERE project_id=$1::text::uuid),'funding_wallet',(SELECT row_to_json(w) FROM game.corp_wallets w WHERE corporation_id=$2 AND account_key=$3))::text AS state",&[&id,&scene.corporation,&scene.funding_key]).await.unwrap().get("state");
        let evidence=evidence.seed_handoff(json!({"project_id":id,"version":"1","verified_status":"completed","verified_progress":2,
            "gateway_context":{"user_id":scene.pilots[0].ids.account,"character_id":scene.actor(0),"application_uuid_hex":hex(&scene.pilots[0].application),"at":at},
            "verified_reserved_cents":3,"verified_allocated_cents":3,"verified_paid_cents":0,"verified_refunded_cents":0,
            "verified_earned_cents":3,"verified_redeemed_units":0,"verified_personal_wallet_unchanged":true,"verified_funding_balance_cents":99_997,
            "advance":{"operation":"terminal::advance","at":at,"result":advance_result},
            "persistent_state_json":state,"persistent_state_size":state.len(),"persistent_state_sha256":infinity_core::hash::sha256_hex(state.as_bytes())}));
        retained=Some((id,name,evidence));
    }).await;
    match result{Ok(())=>{let(id,name,evidence)=retained.unwrap();scene.retain_for_restart(path,&id,&name,evidence);},Err(panic)=>{scene.cleanup().await;std::panic::resume_unwind(panic);}}
}

#[tokio::test]
#[ignore = "requires dedicated initialized SDE database, serialized Lua publication and external flock"]
async fn real_manual_funding_claims_history_and_deadlines_capture() {
    const CHILD: &str = "INFINITY_CORPORATION_PROJECTS_LIFECYCLE_CHILD";
    let mut config=infinity_config::game::GameConfig::default();config.projects.capacity=3;
    crate::tests::init_config_with(config);
    if std::env::var_os(CHILD).is_none() {
        let directory=std::env::temp_dir().join(format!("project-retained-restart-{}-{}",std::process::id(),crate::handshake::random_u64()));
        std::fs::create_dir(&directory).unwrap();let manifest=directory.join("fixture.json");
        let exact="services::projects::tests::lifecycle::real_manual_funding_claims_history_and_deadlines_capture";
        let mut seed=capture::child(exact);seed.env(CHILD,"1").env("INFINITY_PROJECTS_RESTART_SEED",&manifest).env_remove("INFINITY_PROJECTS_RESTART_INPUT");
        let status=seed.status().unwrap();let exit_evidence=capture::seed_exit(&seed,&status,&manifest);
        assert!(status.success(),"real first-process earned-right fixture must commit");
        let status=capture::child(exact).env(CHILD,"1")
            .env("INFINITY_PROJECTS_RESTART_INPUT",&manifest).env("INFINITY_PROJECTS_RESTART_EXIT_EVIDENCE",&exit_evidence).env_remove("INFINITY_PROJECTS_RESTART_SEED").status().unwrap();
        std::fs::remove_dir_all(directory).unwrap();assert!(status.success());return;
    }
    if let Some(path)=std::env::var_os("INFINITY_PROJECTS_RESTART_SEED"){seed_restart(std::path::Path::new(&path)).await;return;}
    let mut scene = Scene::new().await;
    let result = crate::tests::catch_scenario(async {
        // Authored 2027-01-01 UTC. No production clock is changed: the canonical
        // gateway test adapter carries this input through the real request path.
        let at = infinity_core::time::filetime_from_unix_ms(1_798_761_600_000);
        let actor = scene.actor(0);
        let starting_wallet = infinity_economy::wallets::balance(&scene.db,actor).await.unwrap();
        let name = format!("manual-carry-{actor}");
        let complete_name = format!("manual-complete-{actor}");
        let zero_name = format!("manual-zero-{actor}");
        let handoff_bytes=std::fs::read(std::env::var_os("INFINITY_PROJECTS_RESTART_INPUT").unwrap()).unwrap();
        let retained:Value=serde_json::from_slice(&handoff_bytes).unwrap();
        let seed_exit:Value=serde_json::from_slice(&std::fs::read(std::env::var_os("INFINITY_PROJECTS_RESTART_EXIT_EVIDENCE").unwrap()).unwrap()).unwrap();
        assert_eq!(seed_exit["exit"]["success"],true);assert_eq!(seed_exit["exit"]["code"],0);
        assert_eq!(seed_exit["handoff"]["size"],handoff_bytes.len());assert_eq!(seed_exit["handoff"]["sha256"],infinity_core::hash::sha256_hex(&handoff_bytes));
        let seed=&retained["server_evidence"];assert_eq!(seed["classification"],"server-only/not-native-captured");
        assert_eq!(seed["native_outer_written"],false);assert_eq!(seed["captured_union_eligible"],false);assert_eq!(seed["outcome"]["old_deployment_removed"],true);
        assert_eq!(seed_exit["seed_receipt"],seed["receipt"]);assert_eq!(seed_exit["seed_actual_command_argv"],seed["actual_argv"]);
        let state=seed["outcome"]["persistent_state_json"].as_str().unwrap();assert_eq!(seed["outcome"]["persistent_state_size"],state.len());
        assert_eq!(seed["outcome"]["persistent_state_sha256"],infinity_core::hash::sha256_hex(state.as_bytes()));
        if !seed["receipt"].is_null(){
            let current:Value=serde_json::from_str(&std::env::var("CORPORATION_PROJECTS_CAPTURE_RECEIPT").unwrap()).unwrap();
            assert_ne!(seed["receipt"]["run"],current["run"]);assert_ne!(seed["receipt"]["run"],seed["receipt"]["parent"]["run"]);
            assert_eq!(seed["receipt"]["binary"],current["binary"]);assert_eq!(seed["receipt"]["parent"],current["parent"]);
        }
        let retained_name=retained["name"].as_str().unwrap();
        let rows=scene.db.query("SELECT project_id::text AS project_id FROM game.corporation_projects WHERE creator_id=$1 AND draft->>'name'=$2 ORDER BY project_id LIMIT 2",&[&actor,&retained_name]).await.unwrap();
        assert_eq!(rows.len(),1);let retained_id:String=rows[0].get("project_id");assert_eq!(retained["project"],retained_id);
        let retained_goal=super::super::model::uuid(&retained_id).unwrap();
        let retained_row=infinity_storage::dao::projects::instances::get(&scene.db,&retained_id).await.unwrap().unwrap();
        assert_eq!((retained_row.version.as_str(),retained_row.status.as_str(),retained_row.progress),("1","completed",2));
        assert_eq!(crate::lua::content_policy(super::super::NAMESPACE).unwrap().version(),"2");
        super::super::Resources::from_world(&scene.gateway.world).unwrap().policies.resolve(&retained_row.namespace,"1").unwrap();
        let mut operations = Vec::new();
        let request = named("eve_public.goal.api.GetCapacityRequest"); let mut payload = response(&request);
        put(&mut payload,"count",P::U32(0)); put(&mut payload,"capacity",P::U32(infinity_config::game().projects.capacity));
        operations.push(ok("capacity",request,0,at,payload,client("get_capacity",json!({}),json!(infinity_config::game().projects.capacity))));
        operations.push(create(&scene,"carry",&name,&GOAL,&ASSET,10,true,at,"2027-01-01T00:00:00"));
        let mut duplicate = create(&scene,"same-draft",&name,&GOAL,&ASSET,10,true,at,"2027-01-01T00:00:00");
        duplicate.allocation = None; duplicate.notices.clear(); operations.push(duplicate);
        let request = goal_request("Get",&GOAL); let mut payload = response(&request);
        put(&mut payload,"goal",P::Message(attributes(&operations[1].request,actor,scene.corporation,at,0,1,None,&ASSET)));
        operations.push(ok("detail",request,0,at,payload,client("get_goal",json!({"goal_id":uuid(&GOAL)}),formatted(&GOAL,&ASSET,&name,actor,scene.corporation,10,0,true,"2027-01-01T00:00:00"))));
        operations.push(refusal("foreign-detail",goal_request("Get",&GOAL),3,at,404,"get_goal",json!({"goal_id":uuid(&GOAL)}),"GoalMessengerError"));
        let mut denied = manual_op(&scene,"observer-manual",&GOAL,0,1,at,false);
        denied.pilot=2; denied.status=403; denied.status_message="FORBIDDEN".into(); denied.response=None; denied.notices.clear(); denied.client["result"]=json!({"exception":"GoalError"}); operations.push(denied);
        operations.push(manual_op(&scene,"unit-one",&GOAL,0,1,at,false));
        let mut stale = manual_op(&scene,"stale-cas",&GOAL,0,2,at,false);
        stale.status=409; stale.status_message="CONFLICT".into(); stale.response=None; stale.notices.clear(); stale.client["result"]=json!({"exception":"GoalError"}); operations.push(stale);
        operations.push(redeem(&scene,"active-claim",&GOAL,1,at));
        operations.push(redeem(&scene,"duplicate-claim",&GOAL,0,at));
        operations.push(manual_op(&scene,"carry-two",&GOAL,1,2,at,false));
        let request = corp_request("GetMyContributorSummaryForGoal",&GOAL); let mut payload = response(&request);
        put(&mut payload,"summary",P::Message(summary(&GOAL,actor,2,1)));
        operations.push(ok("personal-summary",request,0,at,payload,client("get_my_contributor_summary",json!({"goal_id":uuid(&GOAL)}),json!({"progress":2,"rewards_unclaimed":2}))));
        let mut request = corp_request("GetContributorSummariesForGoal",&GOAL); page(&mut request,25); let mut payload = response(&request);
        put(&mut payload,"summaries",P::List(vec![P::Message(summary(&GOAL,actor,2,1))])); nested(&mut payload,"next_page",|page| put(page,"token",P::String(String::new())));
        operations.push(ok("contributors",request,0,at,payload,client("get_all_contributor_summaries_for_goal",json!({"goal_id":uuid(&GOAL),"size":25,"token":""}),json!(["",[[actor,2]]]))));
        operations.push(page_op("active-page","GetActive","get_active_goal_ids",&[GOAL,race::GOAL],at));
        operations.push(page_op("claim-page","GetMineWithRewards","get_unclaimed_goal_ids",&[GOAL,retained_goal],at));
        let request = goal_request("Close",&GOAL); let mut op=ok("close",request.clone(),0,at,response(&request),client("close_goal",json!({"goal_id":uuid(&GOAL)}),Value::Null));
        let mut closed=notice("close.closed","Closed",&GOAL,actor,public(&scene),json!([uuid(&GOAL)])); sequential(&mut closed.message,"closer",actor);op.notices.push(closed);operations.push(op);
        operations.push(redeem(&scene,"terminal-claim",&GOAL,1,at));
        let mut history=page_op("history","GetInactive","get_inactive_goal_ids",&[GOAL],at);
        nested(&mut history.request,"ended_timespan",|span| { timestamp(span,"start_time",at-FILETIME_SECOND); nested(span,"duration",|duration| put(duration,"seconds",P::I64(2))); });
        history.client["kwargs"]["start_time"]=json!(1_798_761_599_i64); history.client["kwargs"]["duration"]=json!(2);operations.push(history);
        operations.push(create(&scene,"complete",&complete_name,&COMPLETE,&COMPLETE_ASSET,2,true,at+10*FILETIME_SECOND,"2027-01-01T00:00:10"));
        operations.push(manual_op(&scene,"complete-progress",&COMPLETE,0,2,at+10*FILETIME_SECOND,true));
        operations.push(redeem(&scene,"complete-claim",&COMPLETE,2,at+10*FILETIME_SECOND));
        operations.push(create(&scene,"zero",&zero_name,&ZERO,&[0;16],u64::MAX,false,at+20*FILETIME_SECOND,"2027-01-01T00:00:20"));
        let request=goal_request("Delete",&ZERO);let mut deleted=ok("delete-zero",request.clone(),0,at+20*FILETIME_SECOND,response(&request),client("delete_goal",json!({"goal_id":uuid(&ZERO)}),Value::Null));
        deleted.notices.push(notice("delete-zero.deleted","Deleted",&ZERO,actor,public(&scene),json!([uuid(&ZERO)])));operations.push(deleted);
        let expiry_name=format!("manual-expiry-{actor}");
        let mut expiry=create(&scene,"expiry",&expiry_name,&EXPIRE,&EXPIRE_ASSET,10,true,at+30*FILETIME_SECOND,"2027-01-01T00:00:30");
        let deadline=at+FILETIME_DAY;
        timestamp(&mut expiry.request,"timestamp",deadline);
        expiry.client["kwargs"]["expiration"]=json!(deadline);
        expiry.client["kwargs"]["validate_end_date"]=json!(false);
        let goal=attributes(&expiry.request,actor,scene.corporation,expiry.at,0,1,None,&EXPIRE_ASSET);
        put(&mut expiry.notices[0].message,"goal",P::Message(goal));
        expiry.notices[0].client[1]["due_time"]=json!("2027-01-02T00:00:00");
        operations.push(expiry);
        let mut capacity=create(&scene,"capacity-refusal",&format!("over-capacity-{actor}"),&[0;16],&[0;16],1,false,at+31*FILETIME_SECOND,"2027-01-01T00:00:31");
        capacity.status=400;capacity.status_message="at capacity of active goals".into();capacity.response=None;
        capacity.allocation=None;capacity.notices.clear();capacity.client["result"]=json!({"exception":"AtGoalCapacity"});
        operations.push(capacity);
        let request=corp_request("GetMyContributorSummaryForGoal",&retained_goal);let mut payload=response(&request);
        put(&mut payload,"summary",P::Message(summary(&retained_goal,actor,2,0)));
        operations.push(ok("retained-personal-summary",request,0,at,payload,client("get_my_contributor_summary",json!({"goal_id":uuid(&retained_goal)}),json!({"progress":2,"rewards_unclaimed":2}))));
        operations.push(redeem(&scene,"retained-policy-claim",&retained_goal,2,at));
        let expired=notice("deadline.expired","Expired",&EXPIRE,actor,public(&scene),json!([uuid(&EXPIRE)]));
        let mut race=race::Race::prepare(&scene,at+32*FILETIME_SECOND).await;
        operations.insert(1,race.take_create());
        let symbols=[(GOAL,"carry.goal"),(ASSET,"carry.asset"),(COMPLETE,"complete.goal"),(COMPLETE_ASSET,"complete.asset"),(ZERO,"zero.goal"),(EXPIRE,"expiry.goal"),(EXPIRE_ASSET,"expiry.asset"),(race::GOAL,"gap-create.goal"),(race::ASSET,"gap-create.asset")];
        let mut records:Vec<_>=operations.iter().flat_map(|operation|operation.records(&scene)).collect();
        records.extend(race.records(&scene));
        records.push(expected(&expired.id,"protobuf_notice",expired.message.descriptor().full_name(),
            "stored authored deadline and real terminal advance",actor,&expired.recipients,projection(&expired.message),json!({"result":expired.client})));
        for row in &mut records{symbolic(row,&symbols);}
        let mut capture=Capture::freeze("lifecycle","authored requests, roles, exact 0.015 rate and cumulative cent entitlements",records);
        let mut ids=BTreeMap::new();
        for operation in &operations { send(&mut scene,&mut capture,operation,&mut ids).await; }
        let complete_id=super::super::model::id_text(ids.get(COMPLETE.as_slice()).unwrap().as_slice().try_into().unwrap());
        let complete_resources=super::super::Resources::from_world(&scene.gateway.world).unwrap();
        super::super::terminal::advance(&complete_resources,&complete_id,at+10*FILETIME_SECOND).await.unwrap();
        drain(&mut scene,&mut capture,&[],&ids);
        assert_eq!(infinity_storage::dao::projects::instances::get(&scene.db,&complete_id).await.unwrap().unwrap().status,"completed");
        let expiry_id=super::super::model::id_text(ids.get(EXPIRE.as_slice()).unwrap().as_slice().try_into().unwrap());
        let job=infinity_storage::dao::jobs::lock_job(&scene.db,&format!("corporation-projects.expire:{expiry_id}")).await.unwrap().unwrap();
        assert_eq!(job.due_at,deadline);
        assert_eq!(serde_json::from_str::<Value>(&job.payload).unwrap(),json!({"project":expiry_id}));
        let resources=super::super::Resources::from_world(&scene.gateway.world).unwrap();
        super::super::terminal::advance(&resources,&expiry_id,deadline).await.unwrap();
        drain(&mut scene,&mut capture,&[expired],&ids);
        super::super::terminal::advance(&resources,&expiry_id,deadline).await.unwrap();
        drain(&mut scene,&mut capture,&[],&ids);
        let goal=super::super::model::id_text(ids.get(GOAL.as_slice()).unwrap().as_slice().try_into().unwrap());
        let pools=infinity_storage::dao::projects::pools::for_project(&scene.db,&goal).await.unwrap();assert_eq!(pools.len(),1);
        assert_eq!((pools[0].reserved,pools[0].allocated,pools[0].paid,pools[0].refunded),
            (IskAmount::from_cents(15).unwrap(),IskAmount::from_cents(3).unwrap(),IskAmount::from_cents(3).unwrap(),IskAmount::from_cents(12).unwrap()));
        assert_eq!(infinity_economy::wallets::balance(&scene.db,actor).await.unwrap(),starting_wallet.checked_add(IskAmount::from_cents(9).unwrap()).unwrap());
        assert_eq!(infinity_economy::wallets::corp_balance(&scene.db,scene.corporation,scene.funding_key).await.unwrap(),IskAmount::from_cents(99_976).unwrap());
        race.run(&mut scene,&mut capture,&mut ids).await;
        assert_eq!(infinity_economy::wallets::corp_balance(&scene.db,scene.corporation,scene.funding_key).await.unwrap(),IskAmount::from_cents(99_988).unwrap());
        capture.finish();
    }).await;
    scene.cleanup().await;
    if let Err(error)=result { std::panic::resume_unwind(error); }
}
