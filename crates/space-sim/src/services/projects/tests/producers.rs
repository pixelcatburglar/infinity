//! Real project progress from fourteen gameplay methods and two atomic refusals.
//! Goal requests use the original descriptor shapes; producer inputs and rewards
//! are authored before dispatch. Canonical journal receipts, not injected events,
//! drive the real prepared consumer and its private/public notice transports.
use super::*;
use super::gameplay::{Combat,Hull,Mining,Manufacture,InsuredLoss,CapsuleLoss,Salvage};
use infinity_storage::dao::projects;
use infinity_core::{binary_amount::rational,isk::IskAmount};
use super::source_capture::SourceInput;

/// Fill an explicitly unrestricted fixture matcher using the real descriptor.
/// Lists contain one authored alternative; required matcher messages and oneof
/// presence are retained, including explicit false for implant inclusion.
pub(super) fn unrestricted(message: &mut DynamicMessage) {
    let descriptor = message.descriptor();
    for oneof in descriptor.oneofs() {
        let field = ["any","all","match_any_character","character","pvp"]
            .iter().find_map(|name| oneof.fields().find(|f|f.name()==*name))
            .or_else(||oneof.fields().find(|f|f.name().starts_with("free_")&&matches!(f.kind(),prost_reflect::Kind::Bool)))
            .unwrap_or_else(||panic!("fixture needs explicit unrestricted matcher for {}",descriptor.full_name()));
        put(message,field.name(),P::Bool(true));
    }
    for field in descriptor.fields().filter(|f|f.containing_oneof().is_none()) {
        if field.name()=="manufactured_type" { continue; }
        if field.name()=="include_implants" { put(message,field.name(),P::Bool(false)); continue; }
        if let prost_reflect::Kind::Message(child) = field.kind() {
            let mut child = DynamicMessage::new(child); unrestricted(&mut child);
            put(message,field.name(),if field.is_list() { P::List(vec![P::Message(child)]) } else { P::Message(child) });
        }
    }
}


fn method_id(method:&str)->&str { match method {
    "DestroyPlayerShip"=>"KillCapsuleer","RemoteRepairShield"=>"RemoteRepairShields",
    "CaptureFacWarComplex"=>"CaptureFWComplex","DefendFacWarComplex"=>"DefendFWComplex",other=>other,
} }
fn fields(wire:&str,character:Option<i64>,implants:bool)->Value {
    match wire {
        "manual"=>json!({"protobuf":"eve_public.goal.ContributionConfiguration.ManualContributionConfiguration","value":{"fields":{},"present":[],"oneofs":{}}}),
        "damaged_ship"|"pvp_destroyed_ship"=>
            json!({"solar_system":null,"ship":null,"organization":character.map(|c|vec![c])}),
        "remote_shield_repair"|"remote_armor_repair"|"ship_lost_pvp"=>
            json!({"solar_system":null,"ship":null,"organization":character}),
        "kill_npc"|"salvage_wreck"=>json!({"solar_system":null}),
        "mined_ore"=>json!({"solar_system":null,"ore":null}),
        "install_manufacturing_job"=>json!({"item_type":null,"owner":{"hex":hex(b"ON_BEHALF_OF_CHARACTER")},"facility_location":null}),
        "scan_signature"=>json!({"solar_system":null,"signature_type":null}),
        "earned_loyaltypoints"=>json!({"corporation_id":null}),
        "ship_insurance"=>json!({"solar_system":null,"ship":null,"organization":null,"conflict_type":0,"cover_implants":implants}),
        "fw_capture"|"fw_defend"=>json!({"solar_system":null,"faction":null,"complex_type":null}),
        _=>panic!("explicit fixture UI fields required"),
    }
}
fn input_fields(wire:&str,character:Option<i64>,implants:bool)->Value {
    match wire {
        "manual"=>json!({}),
        "install_manufacturing_job"=>json!({"item_type":null,"owner":"ON_BEHALF_OF_CHARACTER","facility_location":null}),
        _=>fields(wire,character,implants),
    }
}
struct Goal {
    create: Operation,
    id: [u8;16],
    method: &'static str,
    wire: &'static str,
}
impl Goal {
    fn new(scene:&Scene,index:u8,method:&'static str,wire:&'static str,target:u64,cap:Option<u64>,implants:bool,at:i64,item:Option<i32>)->Self {
        let id=[index;16]; let asset=[index.wrapping_add(64);16];
        let name=format!("producer-{method}-{}-{index}",scene.actor(0));
        let mut create=lifecycle::create(scene,&format!("create-{index}"),&name,&id,&asset,target,false,at,
            "2026-01-01T00:00:00");
        nested(&mut create.request,"contribution_configuration",|config|nested(config,wire,|method|{
            if wire=="deliver_item"{
                let mut entry=crate::gateway::message::child(&method.descriptor(),"contribution_methods").unwrap();
                sequential(&mut entry,"delivered_item_type",i64::from(item.unwrap()));
                sequential(&mut entry,"office",scene.office);
                put(method,"contribution_methods",P::List(vec![P::Message(entry)]));
            }else{unrestricted(method);}
            if method.descriptor().get_field_by_name("include_implants").is_some() { put(method,"include_implants",P::Bool(implants)); }
        }));
        if let Some(cap)=cap { put(&mut create.request,"contribution_limit",P::U64(cap)); }
        let configured=create.request.get_field_by_name("contribution_configuration").unwrap().into_owned();
        let kwargs=&mut create.client["kwargs"];
        kwargs["method_id"]=json!(method_id(method));
        let input_ui=if wire=="deliver_item"{json!({"item_type":item.unwrap(),"office":scene.office})}else{input_fields(wire,None,implants)};
        let ui=if wire=="deliver_item"{input_ui.clone()}else{fields(wire,None,implants)};
        kwargs["contribution_fields"]=input_ui;
        if cap.is_some() { kwargs["coverage_limit"]=json!(cap); }
        let goal=create.notices[0].message.get_field_by_name("goal").unwrap().as_message().unwrap().clone();
        let mut goal=goal;
        put(&mut goal,"contribution_config",configured);
        if let Some(cap)=cap { put(&mut goal,"contribution_limit",P::U64(cap)); }
        put(&mut create.notices[0].message,"goal",P::Message(goal));
        create.notices[0].client[1]["method_id"]=json!({"hex":hex(method_id(method).as_bytes())});
        create.notices[0].client[1]["contribution_fields"]=ui;
        if cap.is_some() { create.notices[0].client[1]["coverage_limit"]=json!(cap); }
        Self { create,id,method,wire }
    }
    fn target(mut self,actor:i64)->Self {
        let mut config=self.create.request.get_field_by_name("contribution_configuration").unwrap().as_message().unwrap().clone();
        let mut method=config.get_field_by_name(self.wire).unwrap().as_message().unwrap().clone();
        if self.wire=="damaged_ship" {
            nested(&mut method,"attacked_identities",|identities|nested(identities,"sets",|sets|{
                let mut entry=crate::gateway::message::child(&sets.descriptor(),"characters").unwrap();
                sequential(&mut entry,"character",actor);
                put(sets,"characters",P::List(vec![P::Message(entry)]));
            }));
        } else {
            let list=method.get_field_by_name("contribution_methods").unwrap().as_list().unwrap().to_vec();
            let mut entry=list[0].as_message().unwrap().clone();
            nested(&mut entry,"identity",|identity|sequential(identity,"match_character_value",actor));
            put(&mut method,"contribution_methods",P::List(vec![P::Message(entry)]));
        }
        put(&mut config,self.wire,P::Message(method));
        put(&mut self.create.request,"contribution_configuration",P::Message(config.clone()));
        let mut attributes=self.create.notices[0].message.get_field_by_name("goal").unwrap().as_message().unwrap().clone();
        put(&mut attributes,"contribution_config",P::Message(config));
        put(&mut self.create.notices[0].message,"goal",P::Message(attributes));
        self.create.client["kwargs"]["contribution_fields"]=input_fields(self.wire,Some(actor),false);
        self.create.notices[0].client[1]["contribution_fields"]=fields(self.wire,Some(actor),false);
        self
    }
    fn funded(mut self,scene:&Scene)->Self {
        let (goal,asset,_)=self.create.allocation.unwrap();
        let target=self.create.request.get_field_by_name("desired_progress").unwrap().as_u64().unwrap();
        put(&mut self.create.request,"reward_pools",manual("funded-source",target,15_000_000,None)
            .get_field_by_name("reward_pools").unwrap().into_owned());
        self.create.allocation=Some((goal,asset,true));
        self.create.client["kwargs"]["payment"]=json!(0.015);
        put(&mut self.create.notices[0].message,"goal",P::Message(attributes(&self.create.request,scene.actor(0),
            scene.corporation,self.create.at,0,1,None,&asset)));
        let name=self.create.request.get_field_by_name("name").unwrap().as_str().unwrap().to_owned();
        let display=lifecycle::formatted(&goal,&asset,&name,scene.actor(0),scene.corporation,target,0,true,"2026-01-01T00:00:00");
        self.create.notices[0].client[1]["reward"]=display["reward"].clone();
        self
    }
    fn progress(&self,scene:&Scene,prefix:&str,actor:usize,old:u64,new:u64,at:i64)->Vec<Notice>{
        if new==old{return Vec::new();}
        let mut contributed=lifecycle::notice(&format!("{prefix}.contributed"),"Contributed",&self.id,scene.actor(actor),vec![scene.actor(actor)],
            json!([{"uuid":hex(&self.id)},new-old,new]));
        timestamp(&mut contributed.message,"timestamp",at); sequential(&mut contributed.message,"contributor",scene.actor(actor));
        put(&mut contributed.message,"previous_progress",P::U64(old));put(&mut contributed.message,"current_progress",P::U64(new));
        let mut progressed=lifecycle::notice(&format!("{prefix}.progressed"),"Progressed",&self.id,scene.actor(actor),lifecycle::public(scene),json!([{"uuid":hex(&self.id)},new]));
        put(&mut progressed.message,"current_progress",P::U64(new));
        if new==self.create.request.get_field_by_name("desired_progress").unwrap().as_u64().unwrap() {
            return vec![contributed,progressed,lifecycle::notice(&format!("{prefix}.completed"),"Completed",&self.id,
                scene.actor(actor),lifecycle::public(scene),json!([{"uuid":hex(&self.id)}]))];
        }
        vec![contributed,progressed]
    }
}

async fn receipts(scene:&Scene,id:&str,actor:usize,expected_count:i64,expected_units:u64,kind:Option<&str>){
    let rows=scene.db.query("SELECT r.source_key,r.units::text AS units,e.kind,e.origin,e.subject_character_id FROM game.corporation_project_receipts r LEFT JOIN game.progress_events e ON e.event_id::text=r.source_key WHERE r.project_id=$1::text::uuid AND r.character_id=$2 ORDER BY r.source_key",
        &[&id,&scene.actor(actor)]).await.unwrap();
    assert_eq!(i64::try_from(rows.len()).unwrap(),expected_count);
    let mut units=0_u64;
    for row in rows{
        units+=row.get::<_,String>("units").parse::<u64>().unwrap();
        if let Some(kind)=kind{
            assert_eq!(row.get::<_,Option<String>>("kind").as_deref(),Some(kind));
            assert_eq!(row.get::<_,Option<String>>("origin").as_deref(),Some("natural"));
            assert_eq!(row.get::<_,Option<i64>>("subject_character_id"),Some(scene.actor(actor)));
            let source:String=row.get("source_key");
            assert!(matches!(crate::dao::progress::delivery(&scene.db,&crate::progress::DeliveryKey{
                consumer_key:"corporation-projects".into(),event_id:source}).await.unwrap(),crate::dao::progress::DeliveryState::Applied));
        }
    }
    assert_eq!(units,expected_units,"immutable source receipt allocation");
}

async fn frozen_loss(scene:&Scene,insured:&InsuredLoss,capsule:&CapsuleLoss){
    use crate::lua::events::{GameEvent,combat::ValuationCategory as C};
    let original=crate::dao::progress::source(&scene.db,"business",&source_key("LossSettled",insured.hull.ship)).await.unwrap().unwrap();
    let GameEvent::LossSettled{valuation,..}=original.event else{panic!("real settled hull source")};
    assert_eq!(valuation.npc_insurance_paid,insured.payout);
    for (category,kind,quantity) in [(C::Hull,insured.hull.kind,1),(C::Fitting,insured.rig_type,1),(C::Cargo,insured.cargo_type,100)]{
        let component=valuation.components.iter().find(|c|c.category==category&&c.type_id==kind).unwrap();
        assert_eq!(component.quantity,quantity);
        if category!=C::Cargo{assert_eq!(component.destroyed_quantity,Some(quantity));}
        assert_eq!(component.unit_price,scene.gateway.world.sde().prices.get(kind)
            .map(|price|infinity_core::binary_amount::BinaryAmount::from_f64(price.average).unwrap()));
    }
    assert!(scene.db.query_opt("SELECT item_id FROM game.items WHERE item_id=$1",&[&insured.rig]).await.unwrap().is_none());
    let cargo=scene.db.query_opt("SELECT type_id FROM game.items WHERE item_id=$1",&[&insured.cargo]).await.unwrap();
    if let Some(cargo)=cargo{assert_eq!(cargo.get::<_,i32>("type_id"),insured.cargo_type);}
    let body=crate::dao::progress::source(&scene.db,"business",&source_key("LossSettled",capsule.hull.ship)).await.unwrap().unwrap();
    let GameEvent::LossSettled{valuation,..}=body.event else{panic!("real settled body source")};
    assert_eq!(valuation.npc_insurance_paid,IskAmount::ZERO);
    let implants:Vec<_>=valuation.components.iter().filter(|c|c.category==C::DestroyedImplant).collect();
    assert_eq!(implants.len(),1,"protected and dormant implants are not destroyed active-body components");
    assert_eq!((implants[0].type_id,implants[0].quantity,implants[0].destroyed_quantity),(capsule.implant_type,1,Some(1)));
}

async fn cleanup_gameplay(scene:&Scene,hulls:&[(i64,i64)]){
    let actors:Vec<_>=scene.pilots.iter().map(|pilot|pilot.ids.character).collect();
    for &(system,ship) in hulls{
        scene.gateway.world.remove_ball(system,ship).await;
        crate::services::combat::forget_ship(ship);
        crate::services::tests::fixture::cleanup_loss_debris(&scene.db,ship,Some((&scene.gateway.world,system))).await.unwrap();
    }
    scene.gateway.world.flush_positions().await.unwrap();
    let kills:Vec<i64>=scene.db.query("SELECT kill_id FROM game.killmails WHERE victim_id=ANY($1)",&[&actors]).await.unwrap()
        .iter().map(|row|row.get("kill_id")).collect();
    scene.db.transaction(|tx,_:&mut ()|{
        let actors=actors.clone();let kills=kills.clone();Box::pin(async move{
            crate::services::tests::fixture::cleanup_killmail_rewards(tx,&kills).await?;
            tx.execute("DELETE FROM game.map_events WHERE source=$1 AND source_id=ANY($2)",
                &[&(infinity_storage::dao::map_telemetry::EventSource::Killmail as i16),&kills]).await?;
            tx.execute("DELETE FROM game.notifications WHERE receiver_id=ANY($1)",&[&actors]).await?;
            let messages:Vec<i64>=tx.query("SELECT DISTINCT m.message_id FROM game.mail_messages m LEFT JOIN game.mail_status s ON s.message_id=m.message_id WHERE m.sender_id=ANY($1) OR s.char_id=ANY($1)",&[&actors]).await?.iter().map(|row|row.get("message_id")).collect();
            tx.execute("DELETE FROM game.mail_status WHERE message_id=ANY($1)",&[&messages]).await?;
            tx.execute("DELETE FROM game.mail_messages WHERE message_id=ANY($1)",&[&messages]).await?;
            tx.execute("DELETE FROM game.killmails WHERE kill_id=ANY($1)",&[&kills]).await?;
            tx.execute("DELETE FROM game.insurance WHERE owner_id=ANY($1)",&[&actors]).await?;
            tx.execute("DELETE FROM game.jobs WHERE job_id IN(SELECT 'industry.ready:'||job_id::text FROM game.industry_jobs WHERE installer_id=ANY($1))",&[&actors]).await?;
            tx.execute("DELETE FROM game.industry_jobs WHERE installer_id=ANY($1)",&[&actors]).await?;
            tx.execute("DELETE FROM game.blueprints WHERE item_id IN(SELECT item_id FROM game.items WHERE owner_id=ANY($1))",&[&actors]).await?;
            tx.execute("DELETE FROM game.items WHERE owner_id=ANY($1) AND jump_clone_id IS NOT NULL",&[&actors]).await?;
            tx.execute("DELETE FROM game.jump_clones WHERE owner_id=ANY($1)",&[&actors]).await?;
            tx.execute("DELETE FROM game.standings WHERE char_id=ANY($1)",&[&actors]).await?;
            tx.execute("DELETE FROM game.lp_balances WHERE char_id=ANY($1)",&[&actors]).await?;
            tx.execute("DELETE FROM game.npc_bounty_pools WHERE character_id=ANY($1)",&[&actors]).await?;
            for actor in actors{tx.execute("DELETE FROM game.jobs WHERE job_id LIKE 'npc-bounty:'||$1::text||':%'", &[&actor.to_string()]).await?;}
            Ok::<_,infinity_storage::Error>(())
        })
    },|(),()|async{Ok(())}).await.unwrap();
}

fn job(kind:&str)->infinity_storage::jobs::Job {
    infinity_storage::jobs::Job{id:format!("producer-{kind}"),kind:kind.into(),due_at:infinity_core::time::filetime_now(),payload:"{}".into()}
}
async fn consume(scene:&Scene){
    // This is the production complete B3 catch-up kernel, including its
    // prepared-delivery apply/ack lifecycle, not a test copy of the worker.
    let resources=std::sync::Arc::new(super::super::Resources::from_world(&scene.gateway.world).unwrap());
    let batch=std::sync::Arc::new(super::super::progress::batch::Batch::prepare(&resources,scene.corporation).await.unwrap());
    let _market=infinity_economy::market::lock().await;
    scene.db.transaction::<_,_,super::super::Error,crate::db::outbox::Outbox,_,_,_>(|tx,outbox|{
        let batch=batch.clone();let resources=resources.clone();Box::pin(async move{
            batch.prelock(tx,&[],&[]).await?;
            batch.apply(tx,outbox,&resources).await
        })
    },|(),outbox|async{crate::db::outbox::dispatch_world((),outbox,&scene.gateway.world).map_err(super::super::Error::from)})
        .await.unwrap();
}

/// Rights are checked independently of Get responses or notice payloads.
async fn rights(scene:&Scene,id:&str,actor:usize,expected:u64){
    let row=projects::instances::get(&scene.db,id).await.unwrap().unwrap();
    assert_eq!(row.progress,expected);
    let participant=projects::participants::get(&scene.db,id,scene.actor(actor)).await.unwrap().unwrap();
    assert_eq!(participant.progress,expected);
    assert!(projects::participants::entitlements(&scene.db,id,scene.actor(actor)).await.unwrap().is_empty(),
        "unfunded source proof must not create a reward liability");
}

async fn refusal_state(scene:&Scene)->String{
    scene.db.query_one("SELECT json_build_object('wallets',(SELECT json_agg(row_to_json(w) ORDER BY account_key) FROM game.corp_wallets w WHERE corporation_id=$1),'projects',(SELECT json_agg(row_to_json(p) ORDER BY project_id) FROM game.corporation_projects p WHERE corporation_id=$1),'pools',(SELECT json_agg(row_to_json(p) ORDER BY project_id,pool_index) FROM game.corporation_project_pools p WHERE project_id IN(SELECT project_id FROM game.corporation_projects WHERE corporation_id=$1)),'jobs',(SELECT json_agg(row_to_json(j) ORDER BY job_id) FROM game.jobs j WHERE kind LIKE 'corporation-projects.%'),'notices',(SELECT json_agg(row_to_json(n) ORDER BY notification_id) FROM game.notifications n WHERE receiver_id=ANY($2)))::text AS state",
        &[&scene.corporation,&scene.pilots.iter().map(|p|p.ids.character).collect::<Vec<_>>()]).await.unwrap().get("state")
}

struct Source {
    input:SourceInput,
    symbol:String,
    notices:Vec<Notice>,
}
impl Source {
    async fn new(scene:&Scene,symbol:&str,kind:&str,actor:usize,physical:Vec<Value>,notices:Vec<Notice>,count:Option<usize>,known_key:Option<String>)->Self {
        let invocation=matches!(kind,"SignatureResolved"|"LoyaltyPointsEarned");
        let mut authority=serde_json::Map::new();
        let namespace=if invocation { authority.insert("source_namespace".into(),json!("real transaction invocation allocation"));json!({"$source_identity":"source_namespace"}) }else{json!("business")};
        let key=match known_key {Some(key)=>json!(key),None=>{authority.insert("source_key".into(),json!("canonical real source allocation in the business transaction"));json!({"$source_identity":"source_key"})}};
        let ordinal=if matches!(kind,"NpcDestroyed"|"LossSettled"|"PlayerKillCredited") {json!(0)}else{
            authority.insert("ordinal".into(),json!("real checkpoint group or transaction source ordinal allocation"));json!({"$source_identity":"ordinal"})
        };
        let identity=json!({"source_namespace":namespace,"source_key":key,"schema_version":crate::progress::codec::SCHEMA_VERSION,
            "kind":kind,"ordinal":ordinal,"origin":"natural","subject_character_id":scene.actor(actor)});
        let mut input=SourceInput::snapshot(&scene.db,symbol,identity,physical,Value::Object(authority),128).await;
        if let Some(count)=count {
            let name=match kind {"CombatActionsApplied"=>"combat-accepted-actions-max","OreMined"=>"mining-accepted-slices-max",_=>panic!("typed source time only")};
            input=input.with_time_projection(json!({"name":name,"selection":"all-members","exact_count":count,"excluded":[]}));
        }
        Self{input,symbol:symbol.into(),notices}
    }
    fn records(&self)->Vec<Value>{
        self.notices.iter().map(|notice|{
            let mut row=expected(&notice.id,"protobuf_notice",notice.message.descriptor().full_name(),
                "preproducer exact action inputs; every selected positive member is eligible with sufficient project/participant room",
                notice.actor,&notice.recipients,projection(&notice.message),json!({"result":notice.client}));
            if notice.message.descriptor().full_name()=="eve_public.goal.contribution.api.ContributedNotice" {
                row["source_input"]=self.input.template();
                row["value"]["fields"]["timestamp"]=json!({"$source_timestamp":self.symbol});
            }
            row
        }).collect()
    }
}
fn physical(kind:&str,path:&[&str],value:i64)->Value {
    let mut parts=vec![json!("payload"),json!(kind)];parts.extend(path.iter().map(|part|json!(part)));
    json!({"path":parts,"value":value})
}
async fn publish(scene:&mut Scene,capture:&mut Capture,mut sources:Vec<Source>,ids:&BTreeMap<Vec<u8>,Vec<u8>>) {
    for source in sources.iter_mut(){
        source.input.committed(capture);
        source.input.observe(&scene.db,capture).await;
        for notice in &mut source.notices {
            if notice.message.has_field_by_name("timestamp"){timestamp(&mut notice.message,"timestamp",source.input.occurred_at());}
        }
        source.input.consumer_begin(capture);
    }
    consume(scene).await;
    let notices:Vec<_>=sources.iter_mut().flat_map(|source|std::mem::take(&mut source.notices)).collect();
    drain(scene,capture,&notices,ids);
    for source in sources { source.input.consumer_dispatched(capture); }
}
fn source_key(kind:&'static str,id:impl std::fmt::Display)->String {
    crate::db::outbox::SourceKey::canonical(kind,id,0).as_str().to_owned()
}

fn actual_id(goal:&Goal,ids:&BTreeMap<Vec<u8>,Vec<u8>>)->String {
    super::super::model::id_text(ids[goal.id.as_slice()].as_slice().try_into().unwrap())
}
async fn delivery(scene:&mut Scene,item:i64,at:i64) {
    use marshal::Value as M;
    let args=[M::Int(item),M::Int(scene.station)];
    let kwargs=M::dict([("flag",M::Int(i64::from(infinity_core::consts::FLAG_CORP_GOAL_DELIVERIES))),("qty",M::Int(1))]);
    let binding=M::tuple([M::Int(scene.office)]);
    let call=infinity_service::call::Call{request:None,service:"invInventory",method:"Add",args:&args,kwargs:&kwargs,bound:true,bind_params:Some(&binding)};
    let container=crate::services::inventory::access::Container::Item(scene.office);
    crate::services::inventory::project_deliveries::deposit_at(&scene.pilots[1].client,&call,&container,at).await.unwrap();
}

async fn scan_rpc(scene:&mut Scene,capture:&mut Capture,scan:&crate::services::exploration::project_fixture::PreparedScan){
    // Pre-freeze setup publications stay in their original receiver queues
    // until capture exists; retain every frame and its actual recipient.
    for pilot in &mut scene.pilots{
        while let Ok((event,args))=pilot.notifications.try_recv(){
            capture.ancillary(scan.actor,pilot.ids.character,&event,args);
        }
    }
    let args=[scan.request.clone()];let kwargs=marshal::Value::Dict(vec![]);
    let call=infinity_service::call::Call{request:None,service:"scanMgr",method:"RequestScans",
        args:&args,kwargs:&kwargs,bound:true,bind_params:None};
    assert_eq!(crate::services::dispatch(&mut scene.pilots[0].client,&call).await.unwrap(),marshal::Value::None);
    tokio::time::timeout(std::time::Duration::from_secs(10),async {
        loop{
            let(event,args)=scene.pilots[0].notifications.recv().await.unwrap();
            let stopped=event=="OnSystemScanStopped";
            if stopped{
                assert!(args[1].items().unwrap().iter().any(|row|
                    infinity_service::values::value_field(row,"id").and_then(|v|v.as_text()).is_some()),"actual usable scan results");
            }
            capture.ancillary(scan.actor,scene.actor(0),&event,args);
            if stopped{break;}
        }
    }).await.expect("real actor scan completion");
}

fn producer_locations(sde:&infinity_sde::Sde)->(i64,i64,i32){
    let(factory,agent)=crate::services::missions::project_fixture::LoyaltyMission::locations(sde);
    (factory,agent,Hull::cargo_type(sde))
}
async fn undock_near(scene:&mut Scene,hull:Hull){
    use marshal::Value as M;
    let args=[];let kwargs=M::Dict(vec![]);
    let call=infinity_service::call::Call{request:None,service:"ship",method:"Undock",args:&args,kwargs:&kwargs,bound:true,bind_params:None};
    crate::services::dispatch(&mut scene.pilots[2].client,&call).await.unwrap();
    let client=&scene.pilots[2].client;
    assert_eq!((client.session.int("shipid"),client.session.int("solarsystemid")),(Some(hull.ship),Some(hull.system)));
    assert!(scene.gateway.world.with(hull.system,move|s|
        s.pilot_ball(hull.actor).is_some_and(|ball|ball.id==hull.ship)).await.unwrap(),
        "the real undock must register the selected mission hull with its system actor");
}

#[tokio::test]
#[ignore="requires dedicated initialized SDE database, serialized Lua publication and external flock"]
async fn real_fourteen_producers_exact_caps_sources_and_frozen_losses_capture() {
    const CHILD:&str="INFINITY_CORPORATION_PROJECTS_PRODUCERS_CHILD";
    if std::env::var_os(CHILD).is_none(){
        let status=super::capture::child(
            "services::projects::tests::producers::real_fourteen_producers_exact_caps_sources_and_frozen_losses_capture")
            .env(CHILD,"1").status().unwrap();
        assert!(status.success());return;
    }
    let mut scene=Scene::new_with_locations(Some(producer_locations)).await;
    let mut hulls=Vec::new();
    let mission_station=scene.pilots[2].client.session.int("stationid").unwrap();
    let mission_system=scene.pilots[2].client.session.int("solarsystemid2").unwrap();
    let fraction_target=Hull{ship:scene.pilots[2].client.session.int("shipid").unwrap(),
        kind:Hull::cargo_type(scene.gateway.world.sde()),actor:scene.actor(2),system:mission_system};
    hulls.push((fraction_target.system,fraction_target.ship));
    let mut cleanup_scan=None;
    let mut cleanup_mining=None;
    let result=crate::tests::catch_scenario(async {
        let at=infinity_core::time::filetime_from_unix_ms(1_767_225_600_000);
        {
            let _market=infinity_economy::market::lock().await;
            let actor=scene.actor(0);
            scene.db.transaction(|tx,outbox:&mut crate::db::outbox::Outbox|Box::pin(async move{
                infinity_economy::wallets::credit(tx,outbox,actor,IskAmount::from_isk(1_000_000_000.0)?).await
            }),|(),outbox|async{crate::db::outbox::dispatch_world((),outbox,&scene.gateway.world)}).await.unwrap();
        }
        let manufacture=Manufacture::prepare(&mut scene,0).await;
        cleanup_scan=Some(crate::services::exploration::project_fixture::prepare(&mut scene.pilots[0].client).await);
        let scan=cleanup_scan.as_ref().unwrap();hulls.push((scan.system,scan.ship));
        assert_eq!(scene.pilots[0].client.session.int("solarsystemid2"),Some(mission_system));
        let mut b=Combat::new(&scene,fraction_target).await;
        let mut mission=Some(crate::services::missions::project_fixture::LoyaltyMission::prepare(&mut scene.pilots[2].client).await);
        let setup_npcs=mission.as_ref().unwrap().npcs.clone();
        for &npc in &setup_npcs{
            hulls.push((mission_system,npc));
            assert!(b.damage(npc,1.0e12).await);
        }
        mission.as_ref().unwrap().dock_ready(&mut scene.pilots[2].client).await;
        scene.gateway.world.flush_positions().await.unwrap();
        assert!(scene.db.query("SELECT project_id FROM game.corporation_projects WHERE corporation_id=$1",&[&scene.corporation]).await.unwrap().is_empty());
        consume(&scene).await;
        let npc_ids:Vec<_>=setup_npcs.iter().map(i64::to_string).collect();
        let setup_sources=scene.db.query("SELECT event_id::text AS event_id,kind FROM game.progress_events WHERE subject_character_id=$1 AND ((kind='NpcDestroyed' AND payload->'NpcDestroyed'->'npc'->>'item_id'=ANY($2)) OR (kind='CombatActionsApplied' AND payload->'CombatActionsApplied'->'target'->>'item_id'=ANY($2)))",
            &[&scene.actor(2),&npc_ids]).await.unwrap();
        assert_eq!(setup_sources.iter().filter(|row|row.get::<_,String>("kind")=="NpcDestroyed").count(),setup_npcs.len());
        assert_eq!(setup_sources.iter().filter(|row|row.get::<_,String>("kind")=="CombatActionsApplied").count(),setup_npcs.len());
        for source in setup_sources{
            assert!(matches!(crate::dao::progress::delivery(&scene.db,&crate::progress::DeliveryKey{
                consumer_key:"corporation-projects".into(),event_id:source.get("event_id")}).await.unwrap(),
                crate::dao::progress::DeliveryState::Applied),"real setup facts must be normally acknowledged before projects exist");
        }
        let lp=mission.as_ref().unwrap().expected;let issuer=mission.as_ref().unwrap().issuer;
        let loyalty_before=infinity_storage::dao::wallets::loyalty::balance(&scene.db,scene.actor(2),issuer).await.unwrap().unwrap_or(0);
        cleanup_mining=Some(Mining::allocate(&scene,1).await);
        let mining=cleanup_mining.as_ref().unwrap();hulls.push((mining.hull.system,mining.hull.ship));
        let insured_hull=Hull::allocate(&scene,0,Hull::cargo_type(scene.gateway.world.sde())).await;
        hulls.push((insured_hull.system,insured_hull.ship));
        let insured=InsuredLoss::prepare(&mut scene,0,insured_hull).await;
        let capsule=CapsuleLoss::prepare(&scene,0).await;
        hulls.push((capsule.hull.system,capsule.hull.ship));
        let target=Hull::new(&scene,3).await;
        let fraction_victim=Hull::allocate(&scene,3,target.kind).await;
        assert_eq!(fraction_target.kind,target.kind);
        for hull in [target,fraction_victim]{hulls.push((hull.system,hull.ship));}
        let npc_only=Hull::allocate(&scene,0,target.kind).await;hulls.push((npc_only.system,npc_only.ship));
        let late_victim=Hull::allocate(&scene,3,target.kind).await;hulls.push((late_victim.system,late_victim.ship));
        let mut a=Combat::new(&scene,mining.hull).await;
        let mut salvage=Salvage::prepare(&scene,&mining.hull).await;
        let unbountied=gameplay::npc(&scene,a.source.system,false).await;
        let bountied=gameplay::npc(&scene,a.source.system,true).await;
        let npc_killer=gameplay::npc(&scene,a.source.system,false).await;
        for npc in [unbountied,bountied,npc_killer]{hulls.push((a.source.system,npc));}
        let mut goals=Vec::new();
        for (method,wire) in [("DamageShip","damaged_ship"),("RemoteRepairShield","remote_shield_repair"),("RemoteRepairArmor","remote_armor_repair")] {
            for (index,expected,actor) in [(0,11,scene.actor(0)),(1,20,scene.actor(3))] {
                let id=10+u8::try_from(goals.len()).unwrap();
                let _=index;
                goals.push(Goal::new(&scene,id,method,wire,expected,Some(10),false,at,None).target(actor));
            }
        }
        for (method,wire) in [("Manual","manual"),("DeliverItem","deliver_item"),("KillNPC","kill_npc"),("MineOre","mined_ore"),
            ("ManufactureItem","install_manufacturing_job"),("DestroyPlayerShip","pvp_destroyed_ship"),("ScanSignature","scan_signature"),
            ("SalvageWreck","salvage_wreck"),("EarnLoyaltyPoints","earned_loyaltypoints"),("ShipLoss","ship_lost_pvp"),
            ("ShipInsurance","ship_insurance")] {
            let id=10+u8::try_from(goals.len()).unwrap();
            goals.push(Goal::new(&scene,id,method,wire,u64::MAX,None,false,at,(wire=="deliver_item").then_some(mining.ore)));
        }
        goals.push(Goal::new(&scene,27,"ShipInsurance","ship_insurance",u64::MAX,None,true,at,None));
        goals.push(Goal::new(&scene,28,"RemoteRepairArmor","remote_armor_repair",u64::MAX,None,false,at,None).target(scene.actor(3)));
        assert_eq!(goals.iter().map(|g|g.method).collect::<std::collections::BTreeSet<_>>().len(),14);
        goals.push(Goal::new(&scene,29,"DamageShip","damaged_ship",10,None,false,at,None).target(scene.actor(3)).funded(&scene));
        let mut membership=super::governance::Membership::new(&scene,1).await;
        let manual_change=lifecycle::manual_op(&scene,"small-manual",&goals[6].id,0,1,at,false);
        let delivery_item=infinity_storage::dao::items::transfers::insert(&scene.db,mining.ore,scene.actor(1),scene.station,
            infinity_core::consts::FLAG_HANGAR,1).await.unwrap();
        let delivered=goals[7].progress(&scene,"small-delivery",1,0,1,at);
        let mut refusals=Vec::new();
        for (index,method,wire) in [(40,"CaptureFacWarComplex","fw_capture"),(41,"DefendFacWarComplex","fw_defend")]{
            let mut op=Goal::new(&scene,index,method,wire,10,None,false,at,None).create;
            put(&mut op.request,"reward_pools",manual("funded-refusal",10,15_000_000,None).get_field_by_name("reward_pools").unwrap().into_owned());
            op.client["kwargs"]["payment"]=json!(0.015);
            op.client["result"]=json!({"exception":"GoalError"});
            op.status=501;op.status_message="NOT_IMPLEMENTED".into();op.response=None;op.notices.clear();op.allocation=None;refusals.push(op);
        }
        let mut caps=Vec::new();
        for (i,goal) in goals[..6].iter().enumerate(){
            let victim=if i%2==0 {insured.hull.ship}else{target.ship};
            let module=a.modules[i/2];
            caps.push(Source::new(&scene,&format!("cap-{i}"),"CombatActionsApplied",1,
                vec![physical("CombatActionsApplied",&["source","item_id"],a.source.ship),
                    physical("CombatActionsApplied",&["target","item_id"],victim),physical("CombatActionsApplied",&["module_id"],module)],
                goal.progress(&scene,&format!("cap-{i}"),1,0,if i%2==0{11}else{20},at),Some(2),None).await);
        }
        let mut resources=Vec::new();
        for (symbol,kind,physical,goal,actor,quantity,count) in [
            ("npc-zero","NpcDestroyed",physical("NpcDestroyed",&["npc","item_id"],unbountied),8,1,1,None),
            ("npc-bounty","NpcDestroyed",physical("NpcDestroyed",&["npc","item_id"],bountied),8,1,2,None),
            ("mining","OreMined",physical("OreMined",&["context","ship_id"],mining.hull.ship),9,1,7,Some(1)),
            ("manufacturing","ManufacturingInstalled",physical("ManufacturingInstalled",&["product_type"],i64::from(manufacture.product)),10,0,manufacture.units,None),
            ("scan","SignatureResolved",physical("SignatureResolved",&["site_id"],scan.site),12,0,1,None),
            ("salvage","WreckSalvaged",physical("WreckSalvaged",&["wreck_id"],salvage.wreck),13,1,1,None),
            ("loyalty","LoyaltyPointsEarned",physical("LoyaltyPointsEarned",&["issuer_id"],issuer),14,2,lp,None),
        ] {
            let old=if symbol=="npc-bounty"{1}else{0};
            resources.push(Source::new(&scene,symbol,kind,actor,vec![physical],
                goals[goal].progress(&scene,symbol,actor,old,quantity,at),count,None).await);
        }
        let mut losses=Vec::new();
        for (symbol,hull,old_srp,old_implants) in [("insured",insured.hull,0,0),("capsule",capsule.hull,insured.expected,insured.expected)] {
            let (new_srp,new_implants)=if symbol=="insured" {(insured.expected,insured.expected)}else{
                let (plain,_)=rational::accumulate_capped(&insured.remainder,&capsule.without_implants,u64::MAX).unwrap();
                let (body,_)=rational::accumulate_capped(&insured.remainder,&capsule.with_implants,u64::MAX).unwrap();
                (insured.expected+plain,insured.expected+body)
            };
            let mut notices=goals[15].progress(&scene,&format!("{symbol}-victim"),0,if symbol=="insured"{0}else{1},if symbol=="insured"{1}else{2},at);
            notices.extend(goals[16].progress(&scene,&format!("{symbol}-srp"),0,old_srp,new_srp,at));
            notices.extend(goals[17].progress(&scene,&format!("{symbol}-implants"),0,old_implants,new_implants,at));
            losses.push(Source::new(&scene,&format!("{symbol}-loss"),"LossSettled",0,
                vec![physical("LossSettled",&["victim","item_id"],hull.ship)],notices,None,Some(source_key("LossSettled",hull.ship))).await);
            losses.push(Source::new(&scene,&format!("{symbol}-final"),"PlayerKillCredited",1,
                vec![physical("PlayerKillCredited",&["victim","item_id"],hull.ship)],
                goals[11].progress(&scene,&format!("{symbol}-destroy"),1,if symbol=="insured"{0}else{1},if symbol=="insured"{1}else{2},at),
                None,Some(source_key("PlayerKillCredited",format!("{}:{}",hull.ship,scene.actor(1))))).await);
        }
        let mut fractional=Source::new(&scene,"fractional-owner","CombatActionsApplied",1,
            vec![physical("CombatActionsApplied",&["source","item_id"],a.source.ship),
                physical("CombatActionsApplied",&["target","item_id"],fraction_victim.ship),
                physical("CombatActionsApplied",&["module_id"],a.modules[3])],
            goals[18].progress(&scene,"fractional-owner",1,0,1,at),Some(1),None).await;
        let mut records:Vec<_>=goals.iter().flat_map(|goal|goal.create.records(&scene)).collect();
        records.extend(manual_change.records(&scene));records.extend(refusals.iter().flat_map(|op|op.records(&scene)));
        records.extend(membership.records(&scene));
        records.extend(delivered.iter().map(|notice|expected(&notice.id,"protobuf_notice",notice.message.descriptor().full_name(),"authored actual office deposit",notice.actor,&notice.recipients,projection(&notice.message),json!({"result":notice.client}))));
        records.extend(caps.iter().chain(&resources).chain(&losses).chain(std::iter::once(&fractional)).flat_map(Source::records));
        let mut symbols=Vec::new();
        for goal in &goals {
            symbols.push((goal.id,format!("{}.goal",goal.create.id)));
            if let Some((_,asset,true))=goal.create.allocation{symbols.push((asset,format!("{}.asset",goal.create.id)));}
        }
        for record in &mut records {expectations::symbolic(record,&symbols.iter().map(|(id,name)|(*id,name.as_str())).collect::<Vec<_>>());}
        let location_authority=format!("independent real action/quantity/cap/valuation inputs and canonical source selectors; initial factory={}, mission_station={}, system={}, mission_hull_type={}; rig_type={}, rig_pre_damage={}, rig_life_max={}, rig_max_reduce={}, rig_all_seed_increment_bound={}, rig_actual_clamped_increment={}, rig_retail_average_bits={:016x}",
            scene.station,mission_station,mission_system,fraction_target.kind,insured.rig_type,insured.rig_pre_damage,
            insured.rig_life_max,scene.gateway.world.sde().repairable_ship.max_reduce(),insured.rig_loss_increment,
            insured.rig_loss_increment,scene.gateway.world.sde().prices.get(insured.rig_type).unwrap().average.to_bits());
        let mut capture=Capture::freeze("real-producers",&location_authority,records);
        let mut ids=BTreeMap::new();
        for refusal in &refusals {let before=refusal_state(&scene).await;send(&mut scene,&mut capture,refusal,&mut ids).await;assert_eq!(refusal_state(&scene).await,before,"unsupported FW creates have zero wallet/project/pool/job/notice effects");}
        for goal in &goals[6..18] {send(&mut scene,&mut capture,&goal.create,&mut ids).await;}
        send(&mut scene,&mut capture,&manual_change,&mut ids).await;
        delivery(&mut scene,delivery_item,at).await;drain(&mut scene,&mut capture,&delivered,&ids);
        // Distinct real sources are committed one at a time so NPC personal
        // progress remains 0->1->2 with canonical unique death receipts.
        for source in resources {
            let symbol=source.symbol.clone();let mut source=source;source.input.begin(&mut capture);
            match symbol.as_str(){
                "npc-zero"=>{assert!(a.damage(unbountied,1.0e12).await);}
                "npc-bounty"=>{assert!(a.damage(bountied,1.0e12).await);}
                "mining"=>{let row=mining.commit(7).await;assert_eq!(row.quantity,7);crate::services::mining::progress::handle(scene.db.clone(),scene.gateway.world.clone(),job("mining")).await.unwrap();}
                "manufacturing"=>{manufacture.install(&mut scene,0).await;}
                "scan"=>{scan_rpc(&mut scene,&mut capture,&scan).await;scan_rpc(&mut scene,&mut capture,&scan).await;}
                "salvage"=>salvage.finish().await,
                "loyalty"=>mission.take().unwrap().finish(&mut scene.pilots[2].client).await,
                _=>unreachable!(),
            }
            scene.gateway.world.flush_positions().await.unwrap();publish(&mut scene,&mut capture,vec![source],&ids).await;
        }
        insured.hull.admit(&scene).await;
        for hull in [insured.hull,target] {
            let shield=scene.gateway.world.sde().types.attribute(hull.kind,infinity_core::consts::dogma::ATTR_SHIELD_CAPACITY).unwrap();
            assert!(!a.setup_damage(hull.ship,shield+100.0).await);
        }
        scene.gateway.world.flush_positions().await.unwrap();consume(&scene).await;
        drain(&mut scene,&mut capture,&[],&ids);
        for goal in &goals[..6] {send(&mut scene,&mut capture,&goal.create,&mut ids).await;}
        for source in &mut caps {source.input.begin(&mut capture);}
        for (victim,actions) in [(insured.hull.ship,[20.0,1.0]),(target.ship,[10.5,10.5])] {
            a.capped_pair(victim,actions).await;
        }
        scene.gateway.world.flush_positions().await.unwrap();publish(&mut scene,&mut capture,caps,&ids).await;
        for (index,goal) in goals[..6].iter().enumerate(){rights(&scene,&actual_id(goal,&ids),1,if index%2==0{11}else{20}).await;}
        let before_insurance=infinity_economy::wallets::balance(&scene.db,scene.actor(0)).await.unwrap();
        for (offset,hull) in [(0,insured.hull),(2,capsule.hull)] {
            if offset==2 {capsule.hull.admit(&scene).await;}
            let mut pair:Vec<_>=losses.drain(..2).collect();
            for source in &mut pair{source.input.begin(&mut capture);}
            assert!(a.damage(hull.ship,1.0e12).await);
            publish(&mut scene,&mut capture,pair,&ids).await;
            if offset==0{
                assert_eq!(infinity_economy::wallets::balance(&scene.db,scene.actor(0)).await.unwrap().checked_sub(before_insurance).unwrap(),insured.payout);
                let entries=infinity_storage::dao::wallets::journal::list(&scene.db,scene.actor(0),Some(infinity_core::consts::ACCOUNT_CASH),infinity_storage::dao::wallets::journal::Period::Since(0)).await.unwrap();
                let insurance:Vec<_>=entries.iter().filter(|entry|entry.entry_type_id==19).collect();
                assert_eq!(insurance.len(),2);
                assert_eq!(insurance[0].amount,insured.payout);
                assert_eq!(insurance[0].reference_id,i64::from(hull.kind));
                assert_eq!(insurance[0].owner1,infinity_core::consts::OWNER_SCC);
                assert_eq!(insurance[0].owner2,scene.actor(0));
                assert_eq!(infinity_core::isk::IskAmount::parse_decimal(&insurance[0].balance).unwrap(),before_insurance.checked_add(insured.payout).unwrap());
            }
        }
        rights(&scene,&actual_id(&goals[11],&ids),1,2).await;
        rights(&scene,&actual_id(&goals[15],&ids),0,2).await;
        assert!(infinity_storage::dao::items::brain::get(&scene.db,scene.actor(0),capsule.implant).await.unwrap().is_none());
        assert!(infinity_storage::dao::items::brain::get(&scene.db,scene.actor(0),capsule.protected).await.unwrap().is_some());
        assert!(scene.db.query_opt("SELECT item_id FROM game.items WHERE item_id=$1 AND jump_clone_id IS NOT NULL",&[&capsule.dormant]).await.unwrap().is_some());
        frozen_loss(&scene,&insured,&capsule).await;
        let (plain_delta,plain_remainder)=rational::accumulate_capped(&insured.remainder,&capsule.without_implants,u64::MAX).unwrap();
        let (body_delta,body_remainder)=rational::accumulate_capped(&insured.remainder,&capsule.with_implants,u64::MAX).unwrap();
        for (index,delta,remainder) in [(16,plain_delta,plain_remainder),(17,body_delta,body_remainder)]{
            let id=actual_id(&goals[index],&ids);rights(&scene,&id,0,insured.expected+delta).await;
            assert_eq!(projects::participants::get(&scene.db,&id,scene.actor(0)).await.unwrap().unwrap().remainder,remainder);
        }
        npc_only.admit(&scene).await;gameplay::npc_loss(&scene,&npc_only,npc_killer).await;
        consume(&scene).await;drain(&mut scene,&mut capture,&[],&ids);
        rights(&scene,&actual_id(&goals[11],&ids),1,2).await;rights(&scene,&actual_id(&goals[15],&ids),0,2).await;
        let ignored=crate::dao::progress::source(&scene.db,"business",&source_key("LossSettled",npc_only.ship)).await.unwrap().unwrap();
        assert!(matches!(&ignored.event,crate::lua::events::GameEvent::LossSettled{
            conflict:crate::lua::events::combat::ConflictKind::Npc,..}));
        assert!(matches!(crate::dao::progress::delivery(&scene.db,&crate::progress::DeliveryKey{
            consumer_key:"corporation-projects".into(),event_id:ignored.event_id}).await.unwrap(),crate::dao::progress::DeliveryState::Applied),
            "ineligible NPC-only loss is normally acknowledged without project rights");
        send(&mut scene,&mut capture,&goals[18].create,&mut ids).await;
        fraction_victim.admit(&scene).await;
        undock_near(&mut scene,fraction_target).await;
        let empty_armor=scene.gateway.world.sde().types.attribute(fraction_victim.kind,infinity_core::consts::dogma::ATTR_SHIELD_CAPACITY).unwrap()
            +scene.gateway.world.sde().types.attribute(fraction_victim.kind,infinity_core::consts::dogma::ATTR_ARMOR_HP).unwrap();
        assert!(!a.setup_damage(fraction_victim.ship,empty_armor).await);
        scene.gateway.world.flush_positions().await.unwrap();consume(&scene).await;drain(&mut scene,&mut capture,&[],&ids);
        a.fractional_repair(fraction_victim.ship,0.6,false).await;b.fractional_repair(fraction_victim.ship,0.6,false).await;
        scene.gateway.world.flush_positions().await.unwrap();consume(&scene).await;
        drain(&mut scene,&mut capture,&[],&ids);
        let fraction_id=actual_id(&goals[18],&ids);
        assert_eq!(projects::instances::get(&scene.db,&fraction_id).await.unwrap().unwrap().progress,0);
        for actor in [1,2]{assert_eq!(projects::participants::get(&scene.db,&fraction_id,scene.actor(actor)).await.unwrap().unwrap().progress,0);}
        fractional.input.begin(&mut capture);a.fractional_repair(fraction_victim.ship,0.4,true).await;
        scene.gateway.world.flush_positions().await.unwrap();publish(&mut scene,&mut capture,vec![fractional],&ids).await;
        rights(&scene,&fraction_id,1,1).await;
        assert_eq!(projects::participants::get(&scene.db,&fraction_id,scene.actor(2)).await.unwrap().unwrap().progress,0);
        receipts(&scene,&fraction_id,1,2,1,Some("CombatActionsApplied")).await;
        receipts(&scene,&fraction_id,2,1,0,Some("CombatActionsApplied")).await;
        consume(&scene).await;drain(&mut scene,&mut capture,&[],&ids);
        for (index,actor,expected) in [(6,0,1),(7,1,1),(8,1,2),(9,1,7),(10,0,manufacture.units),(12,0,1),(13,1,1),(14,2,lp)]{
            rights(&scene,&actual_id(&goals[index],&ids),actor,expected).await;
        }
        for (index,actor,count,units,kind) in [(6,0,1,1,None),(7,1,1,1,None),(8,1,2,2,Some("NpcDestroyed")),
            (9,1,1,7,Some("OreMined")),(10,0,1,manufacture.units,Some("ManufacturingInstalled")),
            (11,1,2,2,Some("PlayerKillCredited")),(12,0,1,1,Some("SignatureResolved")),
            (13,1,1,1,Some("WreckSalvaged")),(14,2,1,lp,Some("LoyaltyPointsEarned")),(15,0,2,2,Some("LossSettled"))]{
            receipts(&scene,&actual_id(&goals[index],&ids),actor,count,units,kind).await;
        }
        for (index,goal) in goals[..6].iter().enumerate(){receipts(&scene,&actual_id(goal,&ids),1,1,if index%2==0{11}else{20},Some("CombatActionsApplied")).await;}
        for (index,delta,component) in [(16,plain_delta,&capsule.without_implants),(17,body_delta,&capsule.with_implants)]{
            receipts(&scene,&actual_id(&goals[index],&ids),0,1+i64::from(*component!=Default::default()),insured.expected+delta,Some("LossSettled")).await;
        }
        assert_eq!(infinity_storage::dao::wallets::loyalty::balance(&scene.db,scene.actor(2),issuer).await.unwrap(),
            Some(loyalty_before+i64::try_from(lp).unwrap()),"natural net LP source, never spend or transfer");
        // Freeze a genuine first-lethal snapshot, not an unlaunched attempt.
        // Its ordinary loss worker pauses before its first business lock; the
        // real offline/departure/rejoin path must not wait for that future.
        let funding_before=infinity_economy::wallets::corp_balance(&scene.db,scene.corporation,scene.funding_key).await.unwrap();
        send(&mut scene,&mut capture,&goals[19].create,&mut ids).await;
        let late_goal=actual_id(&goals[19],&ids);
        let reserve=IskAmount::from_isk(0.15).unwrap();
        assert_eq!(infinity_economy::wallets::corp_balance(&scene.db,scene.corporation,scene.funding_key).await.unwrap(),
            funding_before.checked_sub(reserve).unwrap());
        late_victim.admit(&scene).await;
        let old_tenure=infinity_storage::dao::corporations::registry::current_tenure(&scene.db,scene.actor(1)).await.unwrap().unwrap().tenure_start;
        let mut paused=super::scheduling::Barrier::loss(late_victim.ship);
        let lethal=tokio::spawn(async move{a.damage(late_victim.ship,1.0e12).await});
        paused.reached().await;
        let final_key=source_key("PlayerKillCredited",format!("{}:{}",late_victim.ship,scene.actor(1)));
        assert!(crate::dao::progress::source(&scene.db,"business",&final_key).await.unwrap().is_none(),
            "the first-lethal snapshot exists but its loss transaction has not committed");
        membership.safe_offline(&mut scene,&mut capture,mining.hull.system,mining.hull.ship).await;
        membership.leave(&mut scene,&mut capture).await;
        let new_tenure=membership.rejoin(&mut scene,&mut capture).await;
        assert_ne!(old_tenure,Some(new_tenure));
        let wallet_before=infinity_economy::wallets::balance(&scene.db,scene.actor(1)).await.unwrap();
        paused.resume();
        assert!(lethal.await.unwrap(),"the original first-lethal loss must finish normally");
        scene.gateway.world.flush_positions().await.unwrap();
        let final_source=crate::dao::progress::source(&scene.db,"business",&final_key).await.unwrap().unwrap();
        let crate::lua::events::GameEvent::PlayerKillCredited{char_id,attacker,victim,final_blow,..}=&final_source.event
            else{panic!("a real first-lethal player loss must retain its final-blow source");};
        assert_eq!((*char_id,attacker.character_id,attacker.corporation_id,victim.item_id,*final_blow),
            (scene.actor(1),Some(scene.actor(1)),Some(scene.corporation),late_victim.ship,true));
        let damage=scene.db.query("SELECT source_key FROM game.progress_events WHERE kind='CombatActionsApplied' AND payload->'CombatActionsApplied'->'target'->>'item_id'=$1 AND subject_character_id=$2 ORDER BY source_key LIMIT 2",
            &[&late_victim.ship.to_string(),&scene.actor(1)]).await.unwrap();
        assert_eq!(damage.len(),1,"the same accepted lethal action has one complete canonical action source");
        let damage_key:String=damage[0].get("source_key");
        let damage_source=crate::dao::progress::source(&scene.db,"business",&damage_key).await.unwrap().unwrap();
        for source in [&damage_source,&final_source]{
            assert!(source.occurred_at<new_tenure,"the accepted action belongs to the old employment window");
            assert!(source.recorded_at>=new_tenure,"its original commit follows the actual rejoin");
        }
        consume(&scene).await;
        drain(&mut scene,&mut capture,&[],&ids);
        let late_project=projects::instances::get(&scene.db,&late_goal).await.unwrap().unwrap();
        assert_eq!((late_project.progress,late_project.status.as_str()),(0,"active"));
        assert!(projects::participants::get(&scene.db,&late_goal,scene.actor(1)).await.unwrap().is_none());
        assert!(projects::participants::entitlements(&scene.db,&late_goal,scene.actor(1)).await.unwrap().is_empty());
        receipts(&scene,&late_goal,1,0,0,None).await;
        let pools=projects::pools::for_project(&scene.db,&late_goal).await.unwrap();assert_eq!(pools.len(),1);
        assert_eq!((pools[0].reserved,pools[0].allocated,pools[0].refunded),(reserve,IskAmount::ZERO,IskAmount::ZERO));
        assert_eq!(infinity_economy::wallets::balance(&scene.db,scene.actor(1)).await.unwrap(),wallet_before,"no old-source tail payment");
        assert_eq!(infinity_economy::wallets::corp_balance(&scene.db,scene.corporation,scene.funding_key).await.unwrap(),
            funding_before.checked_sub(reserve).unwrap());
        for source in [&damage_source,&final_source]{
            assert!(matches!(crate::dao::progress::delivery(&scene.db,&crate::progress::DeliveryKey{
                consumer_key:"corporation-projects".into(),event_id:source.event_id.clone()}).await.unwrap(),
                crate::dao::progress::DeliveryState::Applied),"an ineligible old-tenure source is still normally acknowledged");
        }
        capture.finish();
    }).await;
    if let Some(scan)=cleanup_scan{scan.cleanup(&scene.pilots[0].client).await;}
    if let Some(mining)=cleanup_mining{mining.cleanup().await;}
    cleanup_gameplay(&scene,&hulls).await;
    scene.cleanup().await;
    if let Err(panic)=result{std::panic::resume_unwind(panic);}
}
