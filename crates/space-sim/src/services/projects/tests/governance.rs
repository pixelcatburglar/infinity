//! Real governance kernels used by the existing office and producer exacts.
//! Vote expiry uses the stored deadline as an admitted clock input, never a
//! shortened database deadline or a fabricated sanctioned action.
use super::*;
use super::office::Rpc;
use marshal::Value as M;
use infinity_service::call::Call;
use infinity_storage::dao::corporations::{shares,votes,sanctions,registry};
fn plain(id:&str,pilot:usize,service:&'static str,method:&'static str,args:Vec<M>,bind:Option<i64>)->Rpc{
    Rpc{id:id.into(),pilot,service,method,args,kwargs:M::Dict(vec![]),bind:bind.map(M::Int),result:Ok(M::None),projection:Value::Null,notices:vec![],items:vec![],at:infinity_core::time::filetime_now()}
}
async fn setup(scene:&mut Scene,service:&str,method:&str,args:&[M])->M{
    let kwargs=M::Dict(vec![]);let call=Call{request:None,service,method,args,kwargs:&kwargs,bound:false,bind_params:None};
    crate::services::dispatch(&mut scene.pilots[0].client,&call).await.unwrap()
}
pub(super) async fn decided_kick(scene:&mut Scene,target:i64)->i64{
    crate::services::tests::fixture::organization_content(&scene.db,&scene.pilots[0].client.sde,&scene.gateway.world).await;
    assert!(shares::initialize(&scene.db,scene.corporation,1000).await.unwrap());
    assert!(shares::transfer(&scene.db,scene.corporation,scene.corporation,scene.actor(0),100).await.unwrap());
    let options=M::tuple([M::tuple([M::str("UI/Corporations/CorporationWindow/Politics/ExpelFromCorporation")]),M::tuple([M::str("UI/Corporations/CorporationWindow/Politics/DontExpelFromCorporation")]),M::Int(target),M::None,M::None]);
    let kind=infinity_social::corps::vote_request::VOTE_KICK;
    let result=setup(scene,"voteManager","InsertVoteCase",&[M::unicode("Project earned-right departure"),M::unicode(""),M::Int(kind),options,M::Int(1)]).await;
    assert!(result.as_int().is_some());let corp=scene.corporation;
    let rows=scene.db.query("SELECT id FROM game.corp_vote_cases WHERE corporation_id=$1 AND creator_id=$2 AND title=$3 ORDER BY id LIMIT 2",&[&corp,&scene.actor(0),&"Project earned-right departure"]).await.unwrap();assert_eq!(rows.len(),1);let case=rows[0].get::<_,i64>("id");
    assert_eq!(setup(scene,"voteManager","InsertVote",&[M::Int(corp),M::Int(case),M::Int(0)]).await,M::None);
    let stored=votes::case(&scene.db,case).await.unwrap().unwrap();assert!(stored.closed_at.is_none());
    let job=infinity_storage::dao::jobs::lock_job(&scene.db,&format!("corp.vote.close:{case}")).await.unwrap().unwrap();assert_eq!(job.due_at,stored.ends);assert_eq!(serde_json::from_str::<i64>(&job.payload).unwrap(),case);
    let policy=crate::services::alliances::policy::prepare().unwrap();let window=crate::services::alliances::policy::rules(&policy).unwrap().action_window_ticks;
    let world=scene.gateway.world.clone();let sde=scene.pilots[0].client.sde.clone();let at=stored.ends;
    let _market=infinity_economy::market::lock().await;
    scene.db.transaction(|tx,outbox:&mut crate::db::outbox::Outbox|{let sde=sde.clone();Box::pin(async move{infinity_social::corps::vote_close::close_admitted(tx,&sde,outbox,case,kind,window,move||at).await})},|value,outbox|std::future::ready(crate::db::outbox::dispatch_world(value,outbox,&world))).await.unwrap();
    assert_eq!(votes::case(&scene.db,case).await.unwrap().unwrap().closed_at,Some(at));assert!(!sanctions::get(&scene.db,case).await.unwrap().unwrap().acted_upon);
    case
}
pub(super) fn vote_kick(scene:&Scene,case:i64,notices:Vec<Notice>)->Rpc{
    let mut op=plain("departure",0,"voteManager","ActivateSanctionedAction",vec![M::Int(case)],None);op.notices=notices;assert!(scene.actor(0)>0);op
}
pub(super) async fn earned_manual(scene:&mut Scene)->[u8;16]{
    let name=format!("dissolution-rights-{}",scene.actor(0));let at=infinity_core::time::filetime_now();
    let request=manual(&name,10,15_000_000,None);let pilot=&scene.pilots[0];
    let reply=crate::gateway::corporation_projects::tests::send_at(&scene.gateway,&request,pilot.ids.account,pilot.ids.character,pilot.application,at).await;assert_eq!(reply.status_code,200);
    let rows=scene.db.query("SELECT project_id::text AS id FROM game.corporation_projects WHERE creator_id=$1 AND draft->>'name'=$2 ORDER BY project_id LIMIT 2",&[&scene.actor(0),&name]).await.unwrap();assert_eq!(rows.len(),1);let id=rows[0].get::<_,String>("id");let goal=super::super::model::uuid(&id).unwrap();
    let op=lifecycle::manual_op(scene,"dissolution-seed",&goal,0,2,at,false);
    let reply=crate::gateway::corporation_projects::tests::send_at(&scene.gateway,&op.request,pilot.ids.account,pilot.ids.character,pilot.application,at).await;assert_eq!(reply.status_code,200);
    // These setup requests precede the office capture interval. Validate their
    // complete project stream rather than silently swallowing unexpected notices.
    let public_kinds=[named("eve_public.goal.api.CreatedNotice").descriptor().full_name().to_owned(),lifecycle::notice("setup","Progressed",&goal,scene.actor(0),vec![scene.actor(0)],Value::Null).message.descriptor().full_name().to_owned()];
    let contributed=lifecycle::notice("setup","Contributed",&goal,scene.actor(0),vec![scene.actor(0)],Value::Null).message.descriptor().full_name().to_owned();
    for(index,stream)in scene.streams.iter_mut().enumerate(){let mut kinds=Vec::new();while let Ok(frame)=stream.rx.try_recv(){let(_,message)=crate::gateway::tests::decode_notice(&frame);kinds.push(message.descriptor().full_name().to_owned());}kinds.sort();let mut expected=if index==3{vec![]}else{public_kinds.to_vec()};if index==0{expected.push(contributed.clone());}expected.sort();assert_eq!(kinds,expected);}
    goal
}
pub(super) fn dissolution(scene:&Scene,goal:&[u8;16])->Vec<Rpc>{
    let kick=plain("ordinary-kick",0,"corpRegistry","KickOutMember",vec![M::Int(scene.actor(2))],Some(scene.corporation));
    let mut dissolve=plain("dissolve",0,"corpRegistry","ResignFromCEO",vec![],Some(scene.corporation));
    let actor=scene.actor(0);let mut redeemed=lifecycle::notice("dissolve.redeemed","Redeemed",goal,actor,vec![actor],json!([lifecycle::uuid(goal),2]));put(&mut redeemed.message,"quantity",P::U64(2));
    let mut closed=lifecycle::notice("dissolve.closed","Closed",goal,actor,vec![actor],json!([lifecycle::uuid(goal)]));sequential(&mut closed.message,"closer",actor);dissolve.notices=vec![redeemed,closed];vec![kick,dissolve]
}
pub(super) async fn cleanup_vote(scene:&Scene,case:i64){
    for kind in ["corp.vote.close","corp.sanction.expire"]{crate::scheduler::cancel(&scene.db,&format!("{kind}:{case}")).await.unwrap();}
    scene.db.execute("DELETE FROM game.corp_sanctioned_actions WHERE case_id=$1",&[&case]).await.unwrap();
    for table in ["corp_vote_claims","corp_vote_ballots","corp_vote_snapshot","corp_vote_options"]{scene.db.execute(&format!("DELETE FROM game.{table} WHERE case_id=$1"),&[&case]).await.unwrap();}
    scene.db.execute("DELETE FROM game.corp_vote_cases WHERE id=$1",&[&case]).await.unwrap();scene.db.execute("DELETE FROM game.corp_shares WHERE corporation_id=$1",&[&scene.corporation]).await.unwrap();
}
const APPLICATION:i64=i64::MAX-1024;
pub(super) struct Membership{pilot:usize,corporation:i64,school:i64,text:String,leave:Rpc,open:Rpc,insert:Rpc,offer:Rpc,accept:Rpc}
impl Membership{
    pub(super) async fn new(scene:&Scene,pilot:usize)->Self{
        let corporation=scene.corporation;let actor=scene.actor(pilot);let school=infinity_social::corps::school_corp(&scene.db,scene.gateway.world.sde(),actor).await.unwrap();let text=format!("late-source-rejoin-{actor}-{corporation}");
        let leave=plain("late-leave",0,"corpRegistry","KickOutMember",vec![M::Int(actor)],Some(corporation));
        let open=plain("late-open-recruitment",0,"corpRegistry","UpdateCorporation",vec![M::unicode(""),M::unicode(""),M::Float(0.0),M::Bool(true),M::Float(0.0)],Some(corporation));
        let insert=plain("late-application",pilot,"corpRegistry","InsertApplication",vec![M::Int(corporation),M::unicode(&text)],Some(school));
        let args=|status|vec![M::Int(APPLICATION),M::Int(actor),M::Int(corporation),M::unicode(&text),M::Int(status),M::unicode(""),M::None];
        let offer=plain("late-offer",0,"corpRegistry","UpdateApplicationOffer",args(6),Some(corporation));let accept=plain("late-accept",pilot,"corpRegistry","UpdateApplicationOffer",args(2),Some(school));
        Self{pilot,corporation,school,text,leave,open,insert,offer,accept}
    }
    pub(super) fn records(&self,scene:&Scene)->Vec<Value>{
        let mut rows=Vec::new();for op in [&self.leave,&self.open,&self.insert,&self.offer,&self.accept]{rows.extend(op.records(scene));}
        let selector=json!({"corporation_id":self.corporation,"character_id":scene.actor(self.pilot),"application_text":self.text});
        for row in &mut rows{if row["kind"]=="marshal_request"&&row["identity"]=="corpRegistry.UpdateApplicationOffer"{row["value"]["call"][0][0]=json!({"$allocated":"late.application"});row["application_selector"]=selector.clone();}}
        rows
    }
    pub(super) async fn safe_offline(&self,scene:&mut Scene,capture:&mut Capture,system:i64,ship:i64){
        let pilot=&scene.pilots[self.pilot];let stored=infinity_storage::dao::characters::ship::current(&scene.db,pilot.ids.character).await.unwrap().unwrap();assert_eq!((stored.ship,stored.system,stored.station),(Some(ship),Some(system),None));
        let mut identity=infinity_service::identity::Identity::from_session(&pilot.client.session);assert_eq!(identity.char_id,pilot.ids.character);identity.ship_id=Some(ship);
        let live=scene.gateway.world.online_session(identity.char_id).unwrap();let world=std::sync::Arc::downgrade(&scene.gateway.world);let client_id=pilot.client.login.client_id;
        crate::services::presence::leave(&identity,Some(pilot.ids.account),&scene.db,&scene.gateway.world,&pilot.client.chat,&pilot.client.sde,Some(system),Some(live.session_id),move||{if let Some(world)=world.upgrade(){world.unobserve(client_id);}}).await.unwrap();
        assert!(!scene.gateway.world.is_online(identity.char_id));assert!(scene.gateway.world.with(system,move|actor|actor.pilot_ball(identity.char_id).is_none()).await.unwrap());
        for pilot in &mut scene.pilots{while let Ok((event,args))=pilot.notifications.try_recv(){capture.ancillary(identity.char_id,pilot.ids.character,&event,args);}}
    }
    pub(super) async fn leave(&mut self,scene:&mut Scene,capture:&mut Capture){office::rpc(scene,capture,&self.leave).await;let tenure=registry::current_tenure(&scene.db,scene.actor(self.pilot)).await.unwrap().unwrap();assert_eq!(tenure.corporation_id,self.school,"a pending kick is not a completed departure");}
    pub(super) async fn rejoin(&mut self,scene:&mut Scene,capture:&mut Capture)->i64{
        office::rpc(scene,capture,&self.open).await;
        office::rpc(scene,capture,&self.insert).await;
        let rows=scene.db.query("SELECT application_id FROM game.corp_applications WHERE corporation_id=$1 AND character_id=$2 AND application_text=$3 ORDER BY application_id LIMIT 2",&[&self.corporation,&scene.actor(self.pilot),&self.text]).await.unwrap();assert_eq!(rows.len(),1);let id=rows[0].get::<_,i64>("application_id");assert!(id>0);
        capture.resolve("late.application","application_id",json!(id),"bounded independently looked-up real application allocated identity",json!({"corporation_id":self.corporation,"character_id":scene.actor(self.pilot),"application_text":self.text}),2,vec![json!({"value":id})]);
        self.offer.args[0]=M::Int(id);self.accept.args[0]=M::Int(id);office::rpc(scene,capture,&self.offer).await;office::rpc(scene,capture,&self.accept).await;
        let tenure=registry::current_tenure(&scene.db,scene.actor(self.pilot)).await.unwrap().unwrap();assert_eq!(tenure.corporation_id,self.corporation);tenure.tenure_start.expect("real rejoin must append an employment window")
    }
}
pub(super) async fn cleanup_corporation_votes(scene:&Scene){
    let rows=scene.db.query("SELECT id FROM game.corp_vote_cases WHERE corporation_id=$1 ORDER BY id",&[&scene.corporation]).await.unwrap();
    for row in rows{cleanup_vote(scene,row.get("id")).await;}
}
