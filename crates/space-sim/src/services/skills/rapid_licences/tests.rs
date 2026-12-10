//! Real player stack previews, confirmations, interrupted prefixes and refusals.
//! All expected grants/refunds are calculated before dispatch from startup data
//! and durable fixture state, never by invoking the rapid-licence implementation.
use super::*;
use infinity_core::consts::{FLAG_HANGAR, LOCATION_JUNKYARD, IX_LOCATION_ID, IX_STACK_SIZE};
use infinity_social::skills::{formulas, training};
use infinity_storage::dao::{characters::attributes, skills::{training as skill_dao, queue, history}, items::loading::{Item, ItemQuery}};
use serde_json::{json, Value as Json};
use std::collections::BTreeMap;
#[path = "capture.rs"]
mod capture;
use capture::{Capture, AUTHORITY, project, row};

struct Scene {
    client: Client, _peer: tokio::net::TcpStream,
    fixture: crate::services::tests::fixture::Fixture,
    character: i64, licence: i32, item: Item,
    notices: tokio::sync::mpsc::UnboundedReceiver<(String,Vec<Value>)>,
    targets: Vec<(i32,i32)>, closure: Vec<(i32,i32)>,
    initial: BTreeMap<i32,(i32,i64)>, alpha: bool,
    administrator: i64, grade_preparation: Json,
}
impl Scene {
    async fn new(db: &crate::db::Db, quantity: i64) -> Self {
        let fixture=crate::services::tests::fixture::create(db).await.unwrap();
        let (mut client,peer)=crate::services::tests::client(db.clone(),fixture.character).await;
        client.login.user_id=fixture.account;
        let administrator=infinity_storage::dao::accounts::authentication::register(db,
            &format!("rapid-licence-admin-{}",fixture.account),b"fixture",infinity_core::consts::GM_ROLES,0).await.unwrap().user_id;
        let roles=infinity_storage::dao::accounts::authentication::role(db,administrator).await.unwrap().unwrap();
        crate::services::subscriptions::management::set(db,&client.world,administrator,roles,fixture.account,
            infinity_service::subscriptions::ALPHA,None,0).await.unwrap();
        let grade_preparation=json!({"actor_user":administrator,"actor_roles":roles,"target_user":fixture.account,
            "entry":"subscriptions::management::set","requested_grade":infinity_service::subscriptions::ALPHA});
        let station=client.sde.map.stations().next().unwrap().station_id;
        db.execute("UPDATE game.characters SET station_id=$2 WHERE character_id=$1",&[&fixture.character,&station]).await.unwrap();
        client.session.apply(vec![("stationid",Value::Int(station))]);
        let race=skill_dao::race(db,fixture.character).await.unwrap().unwrap();
        let licence=client.sde.types.iter().filter(|ty| client.sde.rapid_licences.get(ty.type_id).is_some_and(|l|
            l.closure.iter().any(|p|!l.targets.iter().any(|t|t.0==p.0)) &&
            l.closure.iter().any(|&(id,level)| level>client.sde.clone_grades.alpha_cap(race,id))))
            .map(|ty|ty.type_id).min().expect("published licence with implicit prerequisites and Alpha restriction");
        let definition=client.sde.rapid_licences.get(licence).unwrap();
        let targets=definition.targets.clone(); let closure=definition.closure.clone();
        let &(target,level)=targets.first().unwrap();
        let target_points=formulas::sp_for_level(training::skill_type(&client.sde,target).rank,i64::from(level));
        let partial=(target_points/2).max(1);
        skill_dao::starting_skill(db,fixture.character,target,formulas::level_from_points(partial,training::skill_type(&client.sde,target).rank),partial).await.unwrap();
        let &(implicit,implicit_level)=closure.iter().find(|p|!targets.iter().any(|t|t.0==p.0)).unwrap();
        let implicit_points=formulas::sp_for_level(training::skill_type(&client.sde,implicit).rank,i64::from(implicit_level));
        skill_dao::starting_skill(db,fixture.character,implicit,implicit_level,implicit_points).await.unwrap();
        // A paused, legitimate consecutive queue is completely satisfied by the licence.
        let current_level=formulas::level_from_points(partial,training::skill_type(&client.sde,target).rank);
        let rows:Vec<_>=((current_level+1)..=level).enumerate().map(|(pos,l)|queue::QueueEntry {
            position:pos as i32,type_id:target,to_level:l,start_sp:if l==current_level+1 {partial}else{formulas::sp_for_level(training::skill_type(&client.sde,target).rank,i64::from(l-1))},
            dest_sp:formulas::sp_for_level(training::skill_type(&client.sde,target).rank,i64::from(l)),start_time:None,end_time:None,
        }).collect();
        queue::insert_many(db,fixture.character,&rows).await.unwrap();
        let item_id:i64=db.query_one("INSERT INTO game.items (type_id,owner_id,location_id,flag_id,quantity,singleton) VALUES ($1,$2,$3,$4,$5,false) RETURNING item_id",&[&licence,&fixture.character,&station,&FLAG_HANGAR,&quantity]).await.unwrap().get("item_id");
        let item=infinity_service::items::load_items(db,&client.sde,ItemQuery::Id(item_id)).await.unwrap().pop().unwrap();
        let initial=skill_dao::current(db,fixture.character).await.unwrap().into_iter().map(|s|(s.type_id,(s.level,s.skill_points))).collect();
        let grade=infinity_storage::dao::accounts::subscriptions::by_user_opt(db,fixture.account).await.unwrap();
        let alpha=grade.as_ref().map_or(infinity_service::subscriptions::ALPHA,|row|infinity_service::subscriptions::effective_grade(row,filetime_now()))==infinity_service::subscriptions::ALPHA;
        assert!(alpha,"fresh fixture account must have its actual Alpha clone state");
        let (notify,notices)=tokio::sync::mpsc::unbounded_channel(); client.notify_tx=notify;
        Self{client,_peer:peer,fixture,character:fixture.character,licence,item,notices,targets,closure,initial,alpha,administrator,grade_preparation}
    }
    fn args(&self,first:bool,last:bool,active:bool)->Vec<Value> {
        vec![Value::Int(self.item.item_id),Value::Int(i64::from(self.licence)),Value::Bool(first),Value::Bool(last),Value::Bool(active)]
    }
    fn refusal_args(&self)->Vec<Value> {
        let mut args=self.args(false,true,true);
        let other=self.client.sde.types.iter().find(|ty|ty.type_id!=self.licence && self.client.sde.rapid_licences.get(ty.type_id).is_some()).unwrap().type_id;
        args[1]=Value::Int(i64::from(other));
        args
    }
    async fn snapshot(&self)->Json {
        let db=&self.client.db;
        let skills:BTreeMap<_,_>=skill_dao::current(db,self.character).await.unwrap().into_iter().map(|s|(s.type_id.to_string(),json!([s.level,s.skill_points]))).collect();
        let items:Vec<_>=infinity_service::items::load_items(db,&self.client.sde,ItemQuery::Owner(self.character)).await.unwrap().into_iter().map(|i|json!([i.item_id,i.type_id,i.location_id,i.flag_id,i.quantity,i.singleton])).collect();
        let q:Vec<_>=queue::list(db,self.character).await.unwrap().iter().map(|r|json!([r.type_id,r.to_level,r.start_sp,r.dest_sp,r.start_time,r.end_time])).collect();
        let wallet = infinity_economy::wallets::balance(db, self.character).await.unwrap().decimal();
        let mut history:Vec<_>=history::list(db,self.character,1000).await.unwrap().into_iter().map(|r|(r.skill_type_id,r.event_type_id,r.absolute_points)).collect();history.sort();
        json!({"skills":skills,"free_sp":attributes::free_points(db,self.character).await.unwrap(),"items":items,"queue":q,"wallet":wallet,"history":history,"grade_preparation":self.grade_preparation,"after_grade":if self.alpha {infinity_service::subscriptions::ALPHA}else{infinity_service::subscriptions::OMEGA}})
    }
    fn oracle(&self,skills:&mut BTreeMap<i32,(i32,i64)>)->Json {
        let refund:i64=self.targets.iter().map(|&(id,l)|skills.get(&id).map_or(0,|s|s.1).min(formulas::sp_for_level(training::skill_type(&self.client.sde,id).rank,i64::from(l)))).sum();
        let mut changes=Vec::new();
        for &(id,level) in &self.closure {
            let before=skills.get(&id).copied().unwrap_or((0,0));
            if level>before.0 { changes.push(json!({"skillID":id,"skillLevelFrom":before.0,"skillLevelTo":level})); }
            skills.insert(id,(before.0.max(level),before.1.max(formulas::sp_for_level(training::skill_type(&self.client.sde,id).rank,i64::from(level)))));
        }
        json!([changes,refund,self.alpha])
    }
    fn expected_after(&self,before:&Json,count:i64)->Json {
        let mut after=before.clone(); let mut skills=self.initial.clone();let mut free=before["free_sp"].as_i64().unwrap();
        for _ in 0..count { free+=self.oracle(&mut skills)[1].as_i64().unwrap(); }
        after["skills"]=json!(skills.iter().map(|(id,s)|(id.to_string(),json!([s.0,s.1]))).collect::<BTreeMap<_,_>>());
        after["free_sp"]=json!(free);
        if count>0 { after["queue"]=json!([]); }
        let remaining=self.item.quantity-count;
        let items=after["items"].as_array_mut().unwrap();
        if remaining==0 { items.retain(|i|i[0]!=self.item.item_id); } else { for item in items { if item[0]==self.item.item_id {item[4]=json!(remaining);} } }
        if count>0 {
            let mut history:Vec<_>=skills.iter().filter(|&(id,s)| self.initial.get(id)!=Some(s)).map(|(&id,s)|(id,307_i32,s.1)).collect();
            history.sort();after["history"]=json!(history);
        }
        after
    }
    async fn cleanup(self) {
        self.client.db.execute("DELETE FROM game.skill_history WHERE character_id=$1",&[&self.character]).await.unwrap();
        crate::scheduler::cancel(&self.client.db,&format!("{}:{}",infinity_social::skills::completion::KIND,self.character)).await.unwrap();
        crate::services::tests::fixture::cleanup(&self.client.db,self.fixture).await.unwrap();
        self.client.db.execute("DELETE FROM game.accounts WHERE user_id=$1",&[&self.administrator]).await.unwrap();
    }
}

fn plan_call(expected:&mut Vec<Json>,internal:&mut Vec<Json>,scene:&Scene,id:&str,args:&[Value],reply:Json,active_index:Option<i64>,timestamp_min:i64) {
    expected.push(row(&format!("{id}.request"),"request","HandleSkillRapidLicences",id,scene.character,json!([project(&Value::Tuple(args.to_vec())),{}])));
    expected.push(row(&format!("{id}.response"),"response","HandleSkillRapidLicences",id,scene.character,reply.clone()));
    let Some(index)=active_index else {return};
    let mut before_skills=scene.initial.clone();let mut free=0;
    for _ in 0..index {free+=scene.oracle(&mut before_skills)[1].as_i64().unwrap();}
    let old=before_skills.clone();let result=scene.oracle(&mut before_skills);free+=result[1].as_i64().unwrap();
    if result[1].as_i64().unwrap()>0 { expected.push(row(&format!("{id}.OnFreeSkillPointsChanged"),"notification","OnFreeSkillPointsChanged",id,scene.character,json!([free]))); }
    let before_quantity=scene.item.quantity-index; let mut item=scene.item.clone();
    item.quantity=before_quantity;
    let (column,previous)=if before_quantity==1 {item.location_id=LOCATION_JUNKYARD;(IX_LOCATION_ID,scene.item.location_id)}else{item.quantity=before_quantity-1;(IX_STACK_SIZE,before_quantity)};
    let changes=Value::Dict(vec![(Value::Int(column),Value::Int(previous))]);
    expected.push(row(&format!("{id}.OnItemChange"),"notification","OnItemChange",id,scene.character,json!([project(&infinity_service::items::item_row(&item)),project(&changes),null])));
    let infos: BTreeMap<_,_>=before_skills.iter().filter(|&(id,s)|old.get(id)!=Some(s)).map(|(&ty,s)|(ty.to_string(),json!({"typeID":ty,"trainedSkillLevel":s.0,"trainedSkillPoints":s.1,"skillRank":training::skill_type(&scene.client.sde,ty).rank,"virtualSkillLevel":null}))).collect();
    if !infos.is_empty() {
        let mut entry=row(&format!("{id}.OnServerSkillsChanged"),"notification","OnServerSkillsChanged",id,scene.character,json!([infos,null]));
        // Existing dedicated exact timeout is 480 seconds; no production clock seam.
        entry["timestamp_range"]=json!({"min":timestamp_min,"max":timestamp_min+infinity_core::time::filetime_ticks_from_seconds(480)});
        expected.push(entry);
        internal.push(json!({"id":format!("{id}.brain"),"method":"__brain","call_id":id,"recipients":[scene.character],"value":[],"authority":AUTHORITY}));
    }
    expected.push(row(&format!("{id}.OnNewSkillQueueSaved"),"notification","OnNewSkillQueueSaved",id,scene.character,json!([[]])));
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with startup SDE; optional RAPID_LICENCES_CAPTURE_* receipts"]
async fn rapid_licences_real_stack_cancel_confirm_and_interrupted_prefix() {
    crate::tests::init_config();
    let db=crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let mut cancel=Scene::new(&db,2).await;
    let mut stack=Scene::new(&db,2).await;
    let mut interrupted=Scene::new(&db,3).await;
    let outcome=crate::tests::catch_scenario(async {
        let mut expected=vec![];let mut internal=vec![];let mut before=serde_json::Map::new();let mut after=serde_json::Map::new();let mut scenarios=vec![];
        let min=filetime_now();
        for (name,scene,commits) in [("cancel",&cancel,0),("stack",&stack,2),("interrupted",&interrupted,1)] {
            let snapshot=scene.snapshot().await;after.insert(name.into(),scene.expected_after(&snapshot,commits));before.insert(name.into(),snapshot);
            let n=scene.item.quantity;let previews=n;
            let mut simulated=scene.initial.clone();let mut calls=vec![];
            for i in 0..previews {let id=format!("{name}.preview.{i}");let args=scene.args(i==0,i==n-1,false);plan_call(&mut expected,&mut internal,scene,&id,&args,scene.oracle(&mut simulated),None,min);calls.push(id);}
            simulated=scene.initial.clone();
            for i in 0..commits {let id=format!("{name}.active.{i}");let args=scene.args(i==0,i==n-1,true);plan_call(&mut expected,&mut internal,scene,&id,&args,scene.oracle(&mut simulated),Some(i),min);calls.push(id);}
            let covers=match name {"cancel"=>vec!["preview_cancel"],"stack"=>vec!["stack_activate","partial_sp","explicit_refund","alpha"],_=>vec!["interrupted","core_refusal"]};
            if name=="interrupted" {
                let id="interrupted.refusal"; let args=scene.refusal_args();
                expected.push(row(&format!("{id}.request"),"request","HandleSkillRapidLicences",id,scene.character,json!([project(&Value::Tuple(args)),{}])));
                expected.push(row(&format!("{id}.error"),"error","HandleSkillRapidLicences",id,scene.character,json!([infinity_core::messages::MSG_CUSTOM_NOTIFY,{"notify":infinity_core::messages::skills::INVALID_ECONOMY_REQUEST}])));calls.push(id.into());
            }
            scenarios.push(json!({"id":name,"covers":covers,"call_ids":calls,"preview_count":previews,"active_count":commits+if name=="interrupted" {1}else{0},"committed_count":commits,"quantity_before":n,"quantity_after":n-commits,"partial_sp_authority":{"before":scene.initial,"targets":scene.targets,"rule":"sum min(before trained SP, rank threshold); partial target seeded at half threshold"},"explicit_refund_authority":{"explicit":scene.targets,"grant_closure":scene.closure,"rule":"implicit prereq is already trained but is excluded from refund"}}));
        }
        let mut capture=Capture::freeze("rapid-licences",expected,json!({"authority":AUTHORITY,"before":before,"expected_after":after,"scenarios":scenarios}),internal);
        for (name,scene,commits) in [("cancel",&mut cancel,0),("stack",&mut stack,2),("interrupted",&mut interrupted,1)] {
            let n=scene.item.quantity;
            for i in 0..n {let args=scene.args(i==0,i==n-1,false);capture.call(scene,name,&format!("{name}.preview.{i}"),&args).await.unwrap();}
            for i in 0..commits {let args=scene.args(i==0,i==n-1,true);capture.call(scene,name,&format!("{name}.active.{i}"),&args).await.unwrap();}
            if name=="interrupted" {let args=scene.refusal_args();assert!(capture.call(scene,name,"interrupted.refusal",&args).await.is_err());}
        }
        capture.finish();
    }).await;
    cancel.cleanup().await;stack.cleanup().await;interrupted.cleanup().await;
    if let Err(panic)=outcome {std::panic::resume_unwind(panic)}
}
