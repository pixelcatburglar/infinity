//! Real child-process candidate-SDE publication, restoration and disabled-Lua reads.
//! Reuses the parent fixture identity and unconditional cleanup; children never
//! create accounts, Hubs or ACLs and never alter deployed SDE files or database SDE.
use std::{path::PathBuf,sync::Arc};
use prost::Message;
use prost_reflect::{DynamicMessage,ReflectMessage,Value};
use serde::{Serialize,Deserialize};
use crate::{gateway::{self,message,workforce::{self as api,tests::Capture}},services::{workforce::{self,Resources,model::{Configuration,State}},sovereignty}};
use super::super::fixture::{Fixture,Ids,star_position};
const STATE_ENV:&str="INFINITY_WORKFORCE_RESTART_STATE";
const MODE_ENV:&str="INFINITY_WORKFORCE_RESTART_MODE";
const CHILD_TEST:&str="services::sovereignty::tests::integration::workforce_network_restart_player_flow";
#[derive(Serialize,Deserialize)]
struct Snapshot {hub:i64,system:i64,configuration:Configuration,state:State,resources:Vec<u8>}
#[derive(Serialize,Deserialize)]
struct Recorded {parent:u32,account:i64,character:i64,corporation:i64,alliance:i64,orbital:i64,planet:i64,source:i64,version:String,digest:String,rows:Vec<Snapshot>}
fn state_path()->PathBuf {PathBuf::from(std::env::var_os("INFINITY_SKYHOOK_FIXTURE_EVIDENCE").expect("shared fixture identity path")).with_extension("workforce-restart.json")}
pub(super) async fn record(f:&Fixture,hubs:&[(i64,i64)],orbital:i64) {
    let r=super::resources(f);let gateway=gateway::Gateway::new(r.db.clone(),r.world.clone(),Arc::new(infinity_config::Config::default()));
    let mut rows=Vec::new();
    for &(hub,system) in hubs {
        let response=gateway::sov_resources::tests::send(&gateway,&super::request(gateway::sov_resources::HUB,hub),f.ids.account,f.ids.characters[0]).await;
        assert_eq!(response.status_code,200);
        rows.push(Snapshot {hub,system,configuration:workforce::get_configuration(r.clone(),f.identity(0),hub).await.unwrap(),state:workforce::get_state(r.clone(),f.identity(0),hub).await.unwrap(),resources:response.payload.unwrap().value});
    }
    let row=infinity_storage::dao::skyhooks::read(&r.db,orbital).await.unwrap().unwrap();
    let definitions=crate::services::skyhooks::production::current().unwrap();
    let state=Recorded {parent:std::process::id(),account:f.ids.account,character:f.ids.characters[0],corporation:f.ids.corps[0],alliance:f.ids.alliances[0],orbital,planet:row.planet_id,source:row.system_id,version:definitions.package_version(),digest:definitions.digest.clone(),rows};
    std::fs::write(state_path(),serde_json::to_vec_pretty(&state).unwrap()).unwrap();
}
pub(super) fn run_children(ids:Ids) {
    let path=state_path();let state:Recorded=serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!((state.account,state.character),(ids.account,ids.characters[0]));
    // Each stage starts from the loader in a new process. This is not a reload
    // called a restart, and the parent runtime has already been dropped.
    for mode in ["capacity-drop","capacity-restore","disabled"] {
        let mut command=std::process::Command::new(std::env::current_exe().unwrap());
        command.args(["--exact",CHILD_TEST,"--ignored","--test-threads=1","--nocapture"])
            .env(STATE_ENV,&path).env(MODE_ENV,mode).env_remove("INFINITY_WORKFORCE_PROBE");
        let result=command.status().expect("start workforce restart child");
        assert!(result.success(),"workforce {mode} child failed: {result}");
    }
}
pub(super) async fn lose_authority(f:&Fixture,source:(i64,i64)) {
    let ids=f.ids;let position=star_position(&f.resources.sde,source.1);
    f.install_pilot_in_system(0,source.1,position).await;
    sovereignty::lifecycle::transfer(f.resources.clone(),f.identity(0),source.0,ids.corps[0],ids.corps[1]).await.unwrap();
    let before=infinity_storage::dao::sovereignty::systems::read(&f.resources.db,source.1).await.unwrap().unwrap();
    assert_eq!(before.claim_corporation_id,Some(ids.corps[1]));
    let config=Arc::new(infinity_config::Config::default());
    let login=crate::handshake::Login {user_id:ids.account,user_name:"workforce-governance".into(),role:0,client_id:ids.characters[1],session_id:ids.characters[1],language_id:"EN".into()};
    let (_listener,_peer,mut client)=crate::services::tests::connected_client(f.resources.db.clone(),f.resources.sde.clone(),f.resources.world.clone(),config,login).await;
    use marshal::Value as Wire;
    client.session.apply(vec![("charid",Wire::Int(ids.characters[1])),("corpid",Wire::Int(ids.corps[1])),("allianceid",Wire::Int(ids.alliances[0])),("solarsystemid",Wire::Int(ids.systems[1])),("shipid",Wire::Int(ids.ships[1]))]);
    let args=[Wire::Int(ids.corps[1])];let kwargs=Wire::None;let bind=Wire::Tuple(vec![Wire::Int(ids.alliances[0]),Wire::Bool(false)]);
    crate::services::dispatch(&mut client,&infinity_service::call::Call { request: None,service:"allianceRegistry",method:"DeleteMember",args:&args,kwargs:&kwargs,bound:true,bind_params:Some(&bind)}).await.unwrap();
    let after=infinity_storage::dao::sovereignty::systems::read(&f.resources.db,source.1).await.unwrap().unwrap();
    assert_eq!(after.ownership_epoch,before.ownership_epoch+1);
    assert_eq!((after.claim_corporation_id,after.alliance_id),(None,None));
}
pub(super) async fn run() {
    crate::tests::init_config();
    let path=PathBuf::from(std::env::var_os(STATE_ENV).expect("workforce child requires its parent identity"));
    let state:Recorded=serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_ne!(state.parent,std::process::id());
    let mode=std::env::var(MODE_ENV).unwrap();let drop_capacity=mode=="capacity-drop";let disabled=mode=="disabled";
    assert!(drop_capacity || disabled || mode=="capacity-restore");
    let db=crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let mut loaded=crate::sde::load(&db).await.unwrap();
    let old=loaded.sov_resources.planets.iter_mut().find(|p|p.planet==state.planet).unwrap();assert!(old.workforce>0);
    if drop_capacity {old.workforce=0;}
    loaded.sov_resources.validate().unwrap();loaded.sov_resources.validate_references(&loaded.map,&loaded.types).unwrap();
    let sde=Arc::new(loaded);let world=crate::space::World::new(db.clone(),sde.clone(),0);
    let location=infinity_storage::dao::characters::ship::current(&db,state.character).await.unwrap().unwrap();
    let (tx,_rx)=tokio::sync::mpsc::unbounded_channel();world.register_pilot(state.character,tx);
    world.set_online_session(state.character,Some(infinity_core::session::OnlineSession { corp_account_key: None,character_id:state.character,user_id:Some(state.account),session_id:state.character,ship_id:location.ship,station_id:location.station,system_id:location.system,corporation_id:Some(state.corporation),alliance_id:Some(state.alliance),faction_id:None,fleet_id:None,role:0,corporation_role:infinity_core::consts::ROLE_DIRECTOR}));
    let mut stream=gateway::tests::notice_stream(&world,[9;16],state.character,4096);
    let mut config=infinity_config::Config::load(std::mem::size_of::<crate::dao::mining_ledger::progress::ProgressLog>()).unwrap();config.lua.enabled=!disabled;
    crate::lua::initialize_content(&config.lua,&db,&sde).await.unwrap();
    let gateway=gateway::Gateway::new(db.clone(),world.clone(),Arc::new(infinity_config::Config::default()));
    let prior=crate::services::skyhooks::production::current().unwrap();
    let mut historical=message::named(gateway::sov_resources::VERSION).unwrap();
    let mut version=message::child(&historical.descriptor(),"version").unwrap();
    for (field,value) in [("major",prior.major),("minor",prior.minor),("patch",prior.patch)] {message::set(&mut version,field,Value::U32(value)).unwrap();}
    message::set(&mut version,"build_tags",Value::List(vec![Value::String(prior.digest.clone())])).unwrap();
    message::nested(&mut historical,"version",version).unwrap();
    let before_history=gateway::sov_resources::tests::send(&gateway,&historical,state.account,state.character).await;
    assert_eq!(before_history.status_code,200);
    let prepared=if disabled {None} else {
        let seeds:Vec<_>=state.rows.iter().map(|row|row.system).collect();
        Some((crate::services::workforce::network::Prepared::prepare(&db,&seeds).await.unwrap(),crate::services::skyhooks::production::current().unwrap()))
    };
    let chat=crate::chat::Hub::new("test",db.clone(),world.clone());
    crate::lua::start(&config,&db,&sde,&world,&chat).await.unwrap();
    if let Some(prepared)=prepared {
        let before=infinity_storage::dao::skyhooks::read(&db,state.orbital).await.unwrap().unwrap();
        let stale:Result<(),infinity_service::call::CallError>=db.transaction(|tx,outbox:&mut crate::db::outbox::Outbox| {
            let (prepared,old)=prepared.clone();let sde=sde.clone();
            Box::pin(async move {
                assert!(prepared.admit(tx,&[],&[],&[]).await?);
                let locked=prepared.prelock(tx).await?;
                locked.reconcile(tx,outbox,&sde,&old).await
            })
        },|value,outbox| {let world=world.clone();async move {crate::db::outbox::dispatch_world(value,outbox,&world)}}).await;
        assert!(matches!(&stale,Err(error) if sovereignty::is_stale(error)),"old preparation cannot overwrite a new resource activation");
        assert_eq!(infinity_storage::dao::skyhooks::read(&db,state.orbital).await.unwrap().unwrap().revision,before.revision);
        assert_eq!(infinity_storage::dao::skyhooks::read(&db,state.orbital).await.unwrap().unwrap().definitions_version,before.definitions_version);
    }
    assert_eq!(crate::lua::enabled(),!disabled);
    let definitions=crate::services::skyhooks::production::current().unwrap();
    assert_eq!(definitions.digest==state.digest,!drop_capacity);
    assert_eq!(definitions.resources,sde.sov_resources);
    let old=crate::lua::retained_sov_resources(&state.version).unwrap();assert_eq!(old.digest,state.digest);
    assert!(old.resources.planets.iter().find(|p|p.planet==state.planet).unwrap().workforce>0);
    let resources=Resources {db:db.clone(),sde:sde.clone(),world:world.clone()};
    let identity=infinity_service::identity::Identity {char_id:state.character,ship_id:location.ship,corp_id:state.corporation,station_id:location.station,system_id:location.system};
    let original_export=state.rows.iter().find(|r|r.system==state.source).and_then(|r|match &r.state {State::Export {amount,..}=>Some(*amount),_=>None}).unwrap();
    assert!(original_export>0);
    let immediately=workforce::get_state(resources.clone(),identity,state.rows.iter().find(|r|r.system==state.source).unwrap().hub).await.unwrap();
    assert!(matches!(immediately,State::Export {amount,..} if amount==if drop_capacity {0}else{original_export}));
    let after_history=gateway::sov_resources::tests::send(&gateway,&historical,state.account,state.character).await;
    assert_eq!(after_history.status_code,200);
    assert_eq!(after_history.payload.unwrap().value,before_history.payload.unwrap().value,"old authenticated resource definitions remain byte-identical across publication");
    sovereignty::recovery::recover(&sovereignty::Resources {db:db.clone(),sde:sde.clone(),world:world.clone()}).await.unwrap();
    crate::services::skyhooks::recovery::restore(&db,&sde,&world).await.unwrap();
    let mut capture=Capture::new();let mut total_imported=0;let mut total_exported=0;
    for row in &state.rows {
        let mut expected=row.state.clone();
        if drop_capacity {match &mut expected {
            State::Export {amount,..} if row.system==state.source=>*amount=0,
            State::Import {sources}=>for (source,amount) in sources {if *source==state.source {*amount=0;}},
            _=>{},
        }}
        assert_eq!(workforce::get_configuration(resources.clone(),identity,row.hub).await.unwrap(),row.configuration);
        assert_eq!(workforce::get_state(resources.clone(),identity,row.hub).await.unwrap(),expected);
        for (name,field,expected) in [(api::GET_CONFIGURATION,"configuration",api::wire::configuration(&row.configuration).unwrap()),(api::GET_STATE,"state",api::wire::state(&expected).unwrap())] {
            let response=capture.send(&gateway,super::request(name,row.hub),state.account,state.character,&mode,row.hub,200).await.unwrap();assert_eq!(super::message_child(&response,field).encode_to_vec(),expected.encode_to_vec());
        }
        capture.send(&gateway,super::request(api::GET_HUBS,row.hub),state.account,state.character,&mode,row.hub,200).await.unwrap();
        match &expected {State::Import {sources}=>total_imported+=sources.iter().map(|(_,n)|n).sum::<i64>(),State::Export {destination:Some(_),amount}=>total_exported+=amount,_=>{}}
        let mut expected_resources=DynamicMessage::decode(message::response_for(gateway::sov_resources::HUB).unwrap().descriptor(),row.resources.as_slice()).unwrap();
        if drop_capacity {
            let mut workforce=super::message_child(&expected_resources,"workforce");
            if row.system==state.source {message::set(&mut workforce,"local_harvest",Value::U64(0)).unwrap();message::set(&mut workforce,"available",Value::U64(0)).unwrap();}
            if let State::Import {sources}=&row.state {
                if sources.iter().any(|(s,_)|*s==state.source) {let old=workforce.get_field_by_name("available").unwrap().as_u64().unwrap();message::set(&mut workforce,"available",Value::U64(old-original_export as u64)).unwrap();}
            }
            message::nested(&mut expected_resources,"workforce",workforce).unwrap();
        }
        let response=gateway::sov_resources::tests::send(&gateway,&super::request(gateway::sov_resources::HUB,row.hub),state.account,state.character).await;assert_eq!(response.status_code,200);
        let actual=DynamicMessage::decode(message::response_for(gateway::sov_resources::HUB).unwrap().descriptor(),response.payload.unwrap().value.as_slice()).unwrap();assert_eq!(actual.encode_to_vec(),expected_resources.encode_to_vec());
    }
    assert_eq!(total_imported,total_exported);
    let orbital=infinity_storage::dao::skyhooks::read(&db,state.orbital).await.unwrap().unwrap();assert!(orbital.active);assert_eq!(orbital.definitions_version,definitions.package_version());
    capture.drain(&mut stream,&mode);
    if !disabled {assert!(capture.notices.iter().any(|n|n["name"]==api::wire::STATE_CHANGED),"candidate startup publication must issue real changed network notices");}
    if disabled {
        let mut req=super::request(api::CONFIGURE,state.rows[0].hub);message::nested(&mut req,"configuration",api::wire::configuration(&Configuration::Inactive).unwrap()).unwrap();
        let response=gateway::sov_resources::tests::send(&gateway,&req,state.account,state.character).await;assert_ne!(response.status_code,200,"disabled new configuration cannot report success");
    }
    // Dataset and executable identity evidence is emitted by the actual child;
    // the captured bytes above are exclusively real gateway/outbox responses.
    let binary=std::fs::read(std::env::current_exe().unwrap()).unwrap();
    std::fs::write(path.with_extension(format!("{mode}.json")),serde_json::to_vec_pretty(&serde_json::json!({"stage":mode,"parent_process":state.parent,"child_process":std::process::id(),"binary_sha256":infinity_core::hash::sha256_hex(&binary),"old_dataset":state.digest,"new_dataset":definitions.digest,"old_version":state.version,"new_version":definitions.package_version(),"requests":capture.requests,"notices":capture.notices})).unwrap()).unwrap();
}
