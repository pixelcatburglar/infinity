//! Root Lua RPCs and independent persistent observations for the player flows.
//! Co-op vessels split pairs and focus a lone required NPC through real combat.
use super::{capture::{Capture,Step},fixture::{Scene,Pilot,approach},assertions};
use infinity_storage::dao::abyssal::{self as dao,types::{ObjectKind,Run}};
use marshal::Value;
use serde_json::json;

pub(super) fn refusal(code: i64) -> Value {
    Value::tuple([Value::str("AbyssError"),Value::dict([("errors",Value::list([
        Value::tuple([Value::Int(code),Value::Tuple(vec![])])
    ]))])])
}

pub(super) async fn call(capture: &mut Capture, pilot: &mut Pilot, id: String, method: &'static str,
    args: Vec<Value>, coverage: Vec<&'static str>, expected: Value, error: bool) {
    let inputs=json!({"account":pilot.owner.account,"character":pilot.owner.character,"ship":pilot.owner.ship,
        "filament":pilot.key,"mode":pilot.mode,"run":pilot.run});
    capture.call(&mut pilot.client,Step {id,service:"abyssalMgr",method,args,expected,error,coverage},inputs).await;
}

pub(super) async fn deploy(scene: &Scene, capture: &mut Capture, pilot: &mut Pilot, label: &str, coverage: Vec<&'static str>) -> Run {
    Box::pin(async move {
    let args=vec![Value::Int(pilot.key),Value::Int(pilot.mode)];
    call(capture,pilot,format!("{label}-deploy"),"AbyssalEntranceDeployment",
        args,coverage,Value::None,false).await;
    let run=dao::runs::active(&scene.db).await.unwrap().into_iter().find(|r|r.owner_id==pilot.owner.character).unwrap();
    pilot.run=Some(run.run_id);
    if pilot.mode!=1 {
        let entrance=dao::objects::list(&scene.db,run.run_id).await.unwrap().into_iter().find(|o|o.kind==ObjectKind::Entrance).unwrap();
        approach(&mut pilot.client,entrance.object_id).await;
        call(capture,pilot,format!("{label}-entrance"),"AbyssalEntranceGateActivation",
            vec![Value::Int(entrance.object_id)],vec![],Value::None,false).await;
    }
    assertions::member(&pilot.client,run.run_id,1).await;
    let after=dao::runs::get(&scene.db,run.run_id).await.unwrap().unwrap();
    assert!(after.started_at.is_some());
    assert_eq!(after.deadline,Some(after.started_at.unwrap()+after.duration));
    assert!(infinity_storage::dao::items::inventory::type_id(&scene.db,pilot.key).await.unwrap().is_none(),"exact mode key amount consumed once");
    after
    }).await
}

pub(super) async fn ready(capture: &mut Capture, pilot: &mut Pilot, id: &str, coverage: Vec<&'static str>) {
    let before=dao::runs::get(&pilot.client.db,pilot.run.unwrap()).await.unwrap().unwrap();
    let terminal=before.state!=dao::types::RunState::Running;
    call(capture,pilot,id.into(),"ClientIsReady",vec![],coverage,if terminal{refusal(22)}else{Value::None},terminal).await;
    let after=dao::runs::get(&pilot.client.db,pilot.run.unwrap()).await.unwrap().unwrap();
    assert_eq!((after.started_at,after.deadline),(before.started_at,before.deadline),"Ready never restarts the clock");
    assert_eq!(after.revision,before.revision,"Ready is not a second deployment or transfer");
}

pub(super) async fn gate(scene: &Scene, pilot: &Pilot, room: i64) -> i64 {
    let kind=if room==3 {ObjectKind::EndGate}else{ObjectKind::InnerGate};
    dao::objects::list(&scene.db,pilot.run.unwrap()).await.unwrap().into_iter()
        .find(|o|o.room==room && o.kind==kind).expect("independent durable room gate").object_id
}

pub(super) async fn clear(scene: &Scene, pilot: &mut Pilot, room: i64) {
    let run=pilot.run.unwrap();
    let required=dao::objects::list(&scene.db,run).await.unwrap().into_iter()
        .filter(|o|o.room==room && o.kind==ObjectKind::RequiredNpc).collect::<Vec<_>>();
    assert!(!required.is_empty(),"real encounter has required NPCs");
    assert!(!dao::rooms::cleared(&scene.db,run,room,required[0].generation).await.unwrap());
    for target in required {
        kill_required(scene,pilot,&target).await;
    }
    let member=dao::members::get(&scene.db,run,pilot.owner.character).await.unwrap().unwrap();
    assert!(dao::rooms::cleared(&scene.db,run,room,member.generation).await.unwrap());
}

pub(super) async fn deploy_coop(scene: &Scene, capture: &mut Capture, leader: &mut Pilot,
    wingman: &mut Pilot, late: Option<&mut Pilot>, label: &str, coverage: Vec<&'static str>) -> Run {
    Box::pin(async move {
    let args=vec![Value::Int(leader.key),Value::Int(leader.mode)];
    call(capture,leader,format!("{label}-deploy"),"AbyssalEntranceDeployment",
        args,coverage,Value::None,false).await;
    let run=dao::runs::active(&scene.db).await.unwrap().into_iter().find(|r|r.owner_id==leader.owner.character).unwrap();
    assert_eq!(run.state,dao::types::RunState::Open);
    assert_eq!((run.started_at,run.deadline),(None,None),"deployment alone never starts the clock");
    let mut expected=vec![leader.owner.character,wingman.owner.character];
    leader.run=Some(run.run_id);
    wingman.run=Some(run.run_id);
    if let Some(late)=late {
        late.run=Some(run.run_id);
        expected.push(late.owner.character);
    }
    expected.sort_unstable();
    let frozen=dao::members::list(&scene.db,run.run_id).await.unwrap();
    assert_eq!(frozen.iter().map(|m|m.character_id).collect::<Vec<_>>(),expected);
    assert!(frozen.iter().all(|m|m.state==dao::types::MemberState::Eligible && m.room.is_none()));
    assert!(infinity_storage::dao::items::inventory::type_id(&scene.db,leader.key).await.unwrap().is_none(),
        "the complete mode key amount is consumed at deployment, not per entrant");
    let entrance=dao::objects::list(&scene.db,run.run_id).await.unwrap().into_iter()
        .find(|o|o.kind==ObjectKind::Entrance).unwrap().object_id;
    approach(&mut leader.client,entrance).await;
    call(capture,leader,format!("{label}-leader-entrance"),"AbyssalEntranceGateActivation",
        vec![Value::Int(entrance)],vec![],Value::None,false).await;
    assertions::member(&leader.client,run.run_id,1).await;
    let started=dao::runs::get(&scene.db,run.run_id).await.unwrap().unwrap();
    assert_eq!(started.state,dao::types::RunState::Running);
    assert!(started.started_at.is_some());
    assert_eq!(started.deadline,Some(started.started_at.unwrap()+started.duration));
    approach(&mut wingman.client,entrance).await;
    call(capture,wingman,format!("{label}-wingman-entrance"),"AbyssalEntranceGateActivation",
        vec![Value::Int(entrance)],vec![],Value::None,false).await;
    assertions::member(&wingman.client,run.run_id,1).await;
    let after=dao::runs::get(&scene.db,run.run_id).await.unwrap().unwrap();
    assert_eq!((after.started_at,after.deadline),(started.started_at,started.deadline));
    let members=dao::members::list(&scene.db,run.run_id).await.unwrap();
    assert_eq!(members.iter().filter(|m|m.state==dao::types::MemberState::Inside).count(),2);
    assert_eq!(members.iter().filter(|m|m.state==dao::types::MemberState::Eligible).count(),expected.len()-2);
    after
    }).await
}

pub(super) async fn clear_pair(scene: &Scene, leader: &mut Pilot, wingman: &mut Pilot, room: i64) {
    Box::pin(async move {
    let run=leader.run.unwrap();
    assert_eq!(wingman.run,Some(run));
    let required=dao::objects::list(&scene.db,run).await.unwrap().into_iter()
        .filter(|o|o.room==room && o.kind==ObjectKind::RequiredNpc).collect::<Vec<_>>();
    assert!(!required.is_empty(),"real encounter has required NPCs");
    assert!(!dao::rooms::cleared(&scene.db,run,room,required[0].generation).await.unwrap());
    let leader_repair=super::fixture::sustain::repair_module(&leader.client,leader.mode).await;
    let wingman_repair=super::fixture::sustain::repair_module(&wingman.client,wingman.mode).await;
    for target in &required {
        assert!(target.accepted_death_at.is_none());
        approach(&mut leader.client,target.object_id).await;
        approach(&mut wingman.client,target.object_id).await;
        tokio::join!(
            crate::services::tests::fixture::combat::kill_with_repair(&mut leader.client,leader.loadout.as_ref().expect("lawful weapons"),leader_repair,target.object_id),
            crate::services::tests::fixture::combat::kill_with_repair(&mut wingman.client,wingman.loadout.as_ref().expect("lawful weapons"),wingman_repair,target.object_id));
        assert!(dao::objects::get(&scene.db,target.object_id).await.unwrap().unwrap().accepted_death_at.is_some(),
            "ordinary accepted combat death, not despawn, clears objective");
    }
    let member=dao::members::get(&scene.db,run,leader.owner.character).await.unwrap().unwrap();
    assert!(dao::rooms::cleared(&scene.db,run,room,member.generation).await.unwrap());
    }).await
}

async fn kill_required(scene: &Scene, pilot: &mut Pilot, target: &dao::types::Object) {
    Box::pin(async move {
    assert!(target.accepted_death_at.is_none());
    approach(&mut pilot.client,target.object_id).await;
    let repair=super::fixture::sustain::repair_module(&pilot.client,pilot.mode).await;
    crate::services::tests::fixture::combat::kill_with_repair(&mut pilot.client,pilot.loadout.as_ref().expect("lawful weapons"),repair,target.object_id).await;
    assert!(dao::objects::get(&scene.db,target.object_id).await.unwrap().unwrap().accepted_death_at.is_some(),
        "ordinary accepted combat death, not despawn, clears objective");
    }).await
}
