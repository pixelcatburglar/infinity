//! Real fleet RPC flow with an independently authored, frozen pre-action oracle.
//! Bootstrap creates real characters, active hulls, invitations and occupied seats;
//! no fleet business state is seeded or corrupted directly.
use super::*;
use super::reconnect_protocol::rpc;
use crate::services::tests::{self, fixture, journal::{self, Capture, FLEET_CHAT}};
use infinity_service::values::value_field;
use serde_json::{json, Value as Json};

const EXACT: &str = "services::fleets::tests::setup::fleet_setup_and_ship_type_removal_preserve_live_members";
const SAVED: &str = "- setupName: Patrol\n  wingsInfo:\n    patrol:\n      wingName: Patrol\n      wingIdx: 0\n      squadNames: [Line]\n  defaultSquad: [Patrol, 0, Line]\n  isFreeMove: true\n  maxFleetSize: 4\n  motd: Ready\n";

fn scalar(kind: &str, value: impl Into<Json>) -> Json { journal::scalar(kind, value.into()) }
fn refusal(text: &str) -> Json {
    json!({"type":"error","message":messages::MSG_CUSTOM_NOTIFY,"params":{"type":"dict","items":[[scalar("text","notify"),scalar("text",text)]]}})
}
fn frozen_call(plan: &mut Vec<Json>, id: &str, who: i64, method: &str, args: Json, expected: Json, binding: Option<i64>) {
    journal::plan_call(plan,id,who,if binding.is_some() {"fleetObjectHandler"} else {"charMgr"},method,args,expected);
    if let Some(binding) = binding {
        let len=plan.len();
        for row in &mut plan[len-2..] { row["bind_params"]=json!(binding); }
    }
}
fn topology(wing: i64, first: i64, occupied: i64, old_name: &str) -> Json {
    let squad = |id,name:&str| json!({"type":"keyval","fields":[["squadID",scalar("int",id)],["name",scalar("text",name)]]});
    json!({"type":"dict","items":[[scalar("int",wing),{"type":"keyval","fields":[["wingID",scalar("int",wing)],["name",scalar("text","Patrol")],["squads",{"type":"dict","items":[[scalar("int",first),squad(first,"Line")],[scalar("int",occupied),squad(occupied,old_name)]]}]]}]]})
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE and external flock"]
async fn fleet_setup_and_ship_type_removal_preserve_live_members() {
    crate::tests::init_config();
    let db=crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let boss=fixture::create(&db).await.unwrap();
    let qualified=fixture::create(&db).await.unwrap();
    let unqualified=fixture::create(&db).await.unwrap();
    let result=crate::tests::catch_scenario(async {
        let (mut chief,_chief)=tests::client(db.clone(),boss.character).await;
        let (mut pilot,_pilot)=tests::client(db.clone(),qualified.character).await;
        let (mut other,_other)=tests::client(db.clone(),unqualified.character).await;
        pilot.world=chief.world.clone(); other.world=chief.world.clone();
        let world=chief.world.clone();
        let location=fixture::default_location(&chief.sde);
        // Fixture hulls use the existing item/character DAO admission paths.
        for (person,kind) in [(boss,587),(qualified,587),(unqualified,589)] {
            assert!(chief.sde.types.get(kind).is_some());
            let hull=infinity_storage::dao::items::creation::positioned(&db,kind,person.character,location.system,[0.0;3]).await.unwrap();
            infinity_storage::dao::items::ship_assembly::begin_new(&db,&[hull]).await.unwrap();
            infinity_storage::dao::characters::selection::set_ship(&db,person.character,hull).await.unwrap();
        }
        let (tx,mut boss_rx)=tokio::sync::mpsc::unbounded_channel(); world.register_pilot(boss.character,tx);
        let (tx,mut pilot_rx)=tokio::sync::mpsc::unbounded_channel(); world.register_pilot(qualified.character,tx);
        let (tx,mut other_rx)=tokio::sync::mpsc::unbounded_channel(); world.register_pilot(unqualified.character,tx);
        for client in [&chief,&pilot,&other] {
            let character=client.session.int("charid").unwrap();
            world.set_online_session(character,Some(infinity_core::session::OnlineSession {
                corp_account_key:None,character_id:character,user_id:None,session_id:client.session.sid,
                ship_id:None,station_id:None,system_id:Some(location.system),corporation_id:Some(1),
                alliance_id:None,faction_id:None,fleet_id:None,role:0,corporation_role:0,
            }));
        }
        let none=Value::None;
        crate::services::dispatch(&mut chief,&Call {request:None,service:"fleetObjectHandler",method:"CreateFleet",args:&[],kwargs:&none,bound:false,bind_params:None}).await.unwrap();
        let fleet=chief.bound.values().find_map(|(service,param)| (service=="fleetObjectHandler").then(||param.as_int()).flatten()).unwrap();
        rpc(&mut chief,fleet,"Init",&[],&none).await.unwrap();
        let initial=rpc(&mut chief,fleet,"GetWings",&[],&none).await.unwrap();
        let Value::Dict(wings)=initial else {panic!("wing dictionary")};
        let wing=wings[0].0.as_int().unwrap();
        let Value::Dict(squads)=value_field(&wings[0].1,"squads").unwrap() else {panic!("squad dictionary")};
        let first=squads[0].0.as_int().unwrap();
        let occupied=rpc(&mut chief,fleet,"CreateSquad",&[Value::Int(wing)],&none).await.unwrap().as_int().unwrap();
        rpc(&mut chief,fleet,"ChangeSquadName",&[Value::Int(occupied),Value::unicode("Occupied")],&none).await.unwrap();
        let empty=rpc(&mut chief,fleet,"CreateSquad",&[Value::Int(wing)],&none).await.unwrap().as_int().unwrap();
        let empty_wing=rpc(&mut chief,fleet,"CreateWing",&[],&none).await.unwrap().as_int().unwrap();
        for (client,squad) in [(&mut pilot,first),(&mut other,occupied)] {
            let target=client.session.int("charid").unwrap();
            rpc(&mut chief,fleet,"Invite",&[Value::Int(target),Value::Int(wing),Value::Int(squad),Value::Int(ROLE_MEMBER)],&none).await.unwrap();
            rpc(client,fleet,"AcceptInvite",&[],&none).await.unwrap();
        }
        while boss_rx.try_recv().is_ok() {} while pilot_rx.try_recv().is_ok() {} while other_rx.try_recv().is_ok() {}
        let binding=Value::Int(fleet);
        let too_small=SAVED.replace("maxFleetSize: 4","maxFleetSize: 1");
        let invalid=SAVED.replace("wingIdx: 0","wingIdx: 25");
        let mut plan=Vec::new();
        let ok=json!({"type":"none"});
        frozen_call(&mut plan,"save",boss.character,"SaveCharacterSetting",json!(["fleetSetups",SAVED]),ok.clone(),None);
        frozen_call(&mut plan,"cold-settings",boss.character,"GetCharacterSettings",json!([]),json!({"type":"dict","items":[[scalar("text","fleetSetups"),scalar("text",SAVED)]]}),None);
        frozen_call(&mut plan,"load-nonboss",qualified.character,"LoadFleetSetup",json!(["Patrol"]),refusal(messages::fleets::LEADER_REQUIRED),Some(fleet));
        frozen_call(&mut plan,"load-missing",boss.character,"LoadFleetSetup",json!(["Missing"]),refusal(messages::fleets::INVALID_REQUEST),Some(fleet));
        frozen_call(&mut plan,"invalid-save",boss.character,"SaveCharacterSetting",json!(["fleetSetups",invalid]),refusal(messages::character_settings::INVALID_INPUT),None);
        frozen_call(&mut plan,"save-small",boss.character,"SaveCharacterSetting",json!(["fleetSetups",too_small]),ok.clone(),None);
        frozen_call(&mut plan,"load-invalid",boss.character,"LoadFleetSetup",json!(["Patrol"]),refusal(messages::fleets::INVALID_REQUEST),Some(fleet));
        frozen_call(&mut plan,"save-valid",boss.character,"SaveCharacterSetting",json!(["fleetSetups",SAVED]),ok,None);
        frozen_call(&mut plan,"load",boss.character,"LoadFleetSetup",json!(["Patrol"]),scalar("bool",true),Some(fleet));
        frozen_call(&mut plan,"wings",boss.character,"GetWings",json!([]),topology(wing,first,occupied,"Occupied"),Some(fleet));
        frozen_call(&mut plan,"max-size",boss.character,"GetFleetMaxSize",json!([]),scalar("int",4),Some(fleet));
        for (id,calc,expected) in [("count",true,scalar("int",1)),("remove",false,scalar("bool",true))] {
            frozen_call(&mut plan,id,boss.character,"ArrangeMembersByShipType",json!([wing,[587],true,calc]),expected,Some(fleet));
        }
        plan.push(json!({"id":"wing-renamed","kind":"notification","stream":boss.character.to_string(),"service":"OnFleetWingNameChanged","expected":{"type":"tuple","items":[scalar("int",wing),scalar("text","Patrol")]}}));
        for (id,observed) in [
            ("count-unchanged",json!({"members":3,"notifications":0,"unqualified_fleet":fleet})),
            ("removed-session",json!({"fleetid":null,"wingid":null,"squadid":null,"fleetrole":null})),
            ("boss-preserved",json!({"members":2,"boss":boss.character,"qualified":qualified.character,"unqualified":false})),
        ] {plan.push(json!({"id":id,"kind":"state","observed":observed}));}
        let mut capture=Capture::freeze(FLEET_CHAT,"fleet",EXACT,plan);
        capture.call(&mut chief,"save","charMgr","SaveCharacterSetting",&[Value::str("fleetSetups"),Value::str(SAVED)],None).await.unwrap();
        // Fresh Client and DB pool: no session-local setting cache can satisfy this read.
        let cold_db=crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
        let (mut cold,_cold)=tests::client(cold_db,boss.character).await;
        let saved=capture.call(&mut cold,"cold-settings","charMgr","GetCharacterSettings",&[],None).await.unwrap();
        assert_eq!(saved.get("fleetSetups"),Some(&Value::str(SAVED)));
        assert!(capture.call(&mut pilot,"load-nonboss","fleetObjectHandler","LoadFleetSetup",&[Value::str("Patrol")],Some(&binding)).await.is_err());
        assert!(capture.call(&mut chief,"load-missing","fleetObjectHandler","LoadFleetSetup",&[Value::str("Missing")],Some(&binding)).await.is_err());
        assert!(capture.call(&mut chief,"invalid-save","charMgr","SaveCharacterSetting",&[Value::str("fleetSetups"),Value::str(&invalid)],None).await.is_err());
        capture.call(&mut chief,"save-small","charMgr","SaveCharacterSetting",&[Value::str("fleetSetups"),Value::str(&too_small)],None).await.unwrap();
        let before=rpc(&mut chief,fleet,"GetInitState",&[],&none).await.unwrap();
        assert!(capture.call(&mut chief,"load-invalid","fleetObjectHandler","LoadFleetSetup",&[Value::str("Patrol")],Some(&binding)).await.is_err());
        assert_eq!(rpc(&mut chief,fleet,"GetInitState",&[],&none).await.unwrap(),before);
        assert!(boss_rx.try_recv().is_err() && pilot_rx.try_recv().is_err() && other_rx.try_recv().is_err());
        capture.call(&mut chief,"save-valid","charMgr","SaveCharacterSetting",&[Value::str("fleetSetups"),Value::str(SAVED)],None).await.unwrap();
        capture.call(&mut chief,"load","fleetObjectHandler","LoadFleetSetup",&[Value::str("Patrol")],Some(&binding)).await.unwrap();
        let expected_events=["OnFleetWingNameChanged","OnFleetSquadNameChanged","OnFleetSquadDeleted","OnFleetWingDeleted","OnFleetMotdChanged","OnFleetOptionsChanged"];
        for (index,rx) in [&mut boss_rx,&mut pilot_rx,&mut other_rx].into_iter().enumerate() {
            let notices:Vec<_>=std::iter::from_fn(||rx.try_recv().ok()).collect();
            assert_eq!(notices.iter().map(|(event,_)|event.as_str()).collect::<Vec<_>>(),expected_events);
            assert_eq!(notices[2].1,vec![Value::Int(empty)]); assert_eq!(notices[3].1,vec![Value::Int(empty_wing)]);
            if index==0 {capture.notification("wing-renamed",boss.character,&notices[0].0,&notices[0].1);}
        }
        let got=capture.call(&mut chief,"wings","fleetObjectHandler","GetWings",&[],Some(&binding)).await.unwrap();
        let Value::Dict(wings)=got else {panic!("wing dictionary")};
        assert_eq!(wings.len(),1);
        assert_eq!(wings[0].0,Value::Int(wing));
        assert_eq!(value_field(&wings[0].1,"name"),Some(&Value::unicode("Patrol")));
        let Value::Dict(squads)=value_field(&wings[0].1,"squads").unwrap() else {panic!("squad dictionary")};
        assert_eq!(squads.len(),2);
        assert_eq!(value_field(&squads.iter().find(|(id,_)|id.as_int()==Some(first)).unwrap().1,"name"),Some(&Value::unicode("Line")));
        assert_eq!(capture.call(&mut chief,"max-size","fleetObjectHandler","GetFleetMaxSize",&[],Some(&binding)).await.unwrap(),Value::Int(4));
        let args=|calc| [Value::Int(wing),Value::list([Value::Int(587)]),Value::Bool(true),Value::Bool(calc)];
        assert_eq!(capture.call(&mut chief,"count","fleetObjectHandler","ArrangeMembersByShipType",&args(true),Some(&binding)).await.unwrap(),Value::Int(1));
        let notifications=usize::from(boss_rx.try_recv().is_ok())+usize::from(pilot_rx.try_recv().is_ok())+usize::from(other_rx.try_recv().is_ok());
        {let st=state(); capture.state("count-unchanged",json!({"members":st.fleets[&fleet].members.len(),"notifications":notifications,"unqualified_fleet":st.of.get(&unqualified.character)}));}
        capture.call(&mut chief,"remove","fleetObjectHandler","ArrangeMembersByShipType",&args(false),Some(&binding)).await.unwrap();
        let notices:Vec<_>=std::iter::from_fn(||other_rx.try_recv().ok()).collect();
        assert!(notices.iter().any(|(event,_)|event=="OnFleetLeave"));
        let pairs=&notices.iter().find(|(event,_)|event=="__session").unwrap().1;
        set_own_session(&mut other,pairs);
        capture.state("removed-session",json!({"fleetid":other.session.int("fleetid"),"wingid":other.session.int("wingid"),"squadid":other.session.int("squadid"),"fleetrole":other.session.int("fleetrole")}));
        {let st=state(); let f=&st.fleets[&fleet];
            capture.state("boss-preserved",json!({"members":f.members.len(),"boss":f.members.iter().find_map(|(id,m)|(m.job & JOB_CREATOR!=0).then_some(id)),"qualified":st.of.get(&qualified.character).map(|_|qualified.character),"unqualified":st.of.contains_key(&unqualified.character)}));
            assert_eq!(f.members[&boss.character].role,ROLE_LEADER);
        }
        // The actual creation path is also exercised, independently of captured IDs.
        let expanded=SAVED.replace("squadNames: [Line]","squadNames: [Line, Reserve, Support]")
            .replace("  defaultSquad:","    reserve:\n      wingName: Reserve\n      wingIdx: 1\n      squadNames: [Backup]\n  defaultSquad:");
        let empty_kwargs=Value::Dict(vec![]);
        crate::services::dispatch(&mut chief,&Call {request:None,service:"charMgr",method:"SaveCharacterSetting",args:&[Value::str("fleetSetups"),Value::str(expanded)],kwargs:&empty_kwargs,bound:false,bind_params:None}).await.unwrap();
        rpc(&mut chief,fleet,"LoadFleetSetup",&[Value::str("Patrol")],&none).await.unwrap();
        assert_eq!(state().fleets[&fleet].wings[0].squads.len(),3);
        {let st=state(); let f=&st.fleets[&fleet]; assert_eq!(f.wings.len(),2); assert_eq!(f.wings[1].name,"Reserve"); assert_eq!(f.wings[1].squads[0].name,"Backup");}
        capture.finish();
        // Generic blobs retain byte/string flavour; reads on another character
        // cannot see them, and an oversize replacement leaves the original intact.
        let values=[Value::Bytes(vec![0,255]),Value::unicode("\u{5907}\u{4efd}\u{1f680}")];
        for value in &values {
            crate::services::dispatch(&mut chief,&Call {request:None,service:"charMgr",method:"SaveCharacterSetting",args:&[Value::str("opaque"),value.clone()],kwargs:&empty_kwargs,bound:false,bind_params:None}).await.unwrap();
            let read=crate::services::dispatch(&mut cold,&Call {request:None,service:"charMgr",method:"GetCharacterSettings",args:&[],kwargs:&empty_kwargs,bound:false,bind_params:None}).await.unwrap();
            assert_eq!(read.get("opaque"),Some(value));
            let other=crate::services::dispatch(&mut pilot,&Call {request:None,service:"charMgr",method:"GetCharacterSettings",args:&[],kwargs:&empty_kwargs,bound:false,bind_params:None}).await.unwrap();
            assert!(other.get("opaque").is_none());
        }
        assert!(crate::services::dispatch(&mut chief,&Call {request:None,service:"charMgr",method:"SaveCharacterSetting",args:&[Value::str("opaque"),Value::unicode("\u{1f680}".repeat(51201))],kwargs:&empty_kwargs,bound:false,bind_params:None}).await.is_err());
        let read=crate::services::dispatch(&mut cold,&Call {request:None,service:"charMgr",method:"GetCharacterSettings",args:&[],kwargs:&empty_kwargs,bound:false,bind_params:None}).await.unwrap();
        assert_eq!(read.get("opaque"),Some(&values[1]));
        crate::services::dispatch(&mut chief,&Call {request:None,service:"charMgr",method:"DeleteCharacterSetting",args:&[Value::str("opaque")],kwargs:&empty_kwargs,bound:false,bind_params:None}).await.unwrap();
        let read=crate::services::dispatch(&mut cold,&Call {request:None,service:"charMgr",method:"GetCharacterSettings",args:&[],kwargs:&empty_kwargs,bound:false,bind_params:None}).await.unwrap();
        assert!(read.get("opaque").is_none());
        rpc(&mut chief,fleet,"DisbandFleet",&[],&none).await.unwrap();
        for person in [boss,qualified,unqualified] {world.unregister_pilot_generation(person.character,None);}
    }).await;
    {let mut st=state(); for person in [boss,qualified,unqualified] {if let Some(id)=st.of.remove(&person.character) {st.fleets.remove(&id);}}}
    for person in [boss,qualified,unqualified] {fixture::cleanup(&db,person).await.unwrap();}
    if let Err(panic)=result {std::panic::resume_unwind(panic);}
}
