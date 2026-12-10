//! A real second-process disabled-Lua restore stage for the deployed orbital.
//! The parent first drops its Tokio runtime, then invokes this exact ignored
//! test in the same executable. The parent retains unconditional fixture cleanup.
use super::fixture::Ids;
use infinity_storage::dao::skyhooks;
use crate::services::skyhooks::{self as service,model::Resources};
const STATE_ENV:&str="INFINITY_SKYHOOK_RESTART_STATE";
const CHILD_TEST:&str="services::sovereignty::tests::integration::skyhook_disabled_restart_player_flow";
pub(super) fn run_child(ids:Ids) {
    let state=serde_json::to_string(&(ids.account,ids.characters[1],ids.systems[0],ids.corps[1])).unwrap();
    if let Some(path)=std::env::var_os("INFINITY_SKYHOOK_RESTART_EVIDENCE") {std::fs::write(path,&state).unwrap();}
    let result=std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact",CHILD_TEST,"--ignored","--test-threads=1","--nocapture"])
        .env(STATE_ENV,state).status().expect("start disabled restart test process");
    assert!(result.success(),"disabled restart stage failed: {result}");
}
pub(super) async fn run() {
    let state=std::env::var(STATE_ENV).expect("run only as the child of the real skyhook player flow");
    let (account,character,system,corporation):(i64,i64,i64,i64)=serde_json::from_str(&state).unwrap();
    crate::tests::init_config();
    let db=crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde=std::sync::Arc::new(crate::sde::load(&db).await.unwrap());
    let world=crate::space::World::new(db.clone(),sde.clone(),0);
    let mut config=infinity_config::Config::load(std::mem::size_of::<crate::dao::mining_ledger::progress::ProgressLog>()).unwrap();
    config.lua.enabled=false;
    crate::lua::initialize_content(&config.lua,&db,&sde).await.unwrap();
    assert!(!crate::lua::enabled());
    let before=skyhooks::list(&db,Some(system),Some(corporation)).await.unwrap();
    assert_eq!(before.len(),1,"the parent leaves exactly its surviving transferred orbital");
    let item=before[0].item_id;
    let stock_before=skyhooks::stocks(&db,item).await.unwrap();
    service::recovery::restore(&db,&sde,&world).await.unwrap();
    let after=skyhooks::read(&db,item).await.unwrap().unwrap();
    assert!(after.active);assert_eq!(after.corporation_id,corporation);assert_eq!(after.link_ship,None);
    assert_eq!(after.definitions_version,service::production::current().unwrap().package_version());
    let definitions=service::production::current().unwrap();
    let planet=definitions.resources.planets.iter().find(|planet|planet.planet==after.planet_id).unwrap();
    for stock in skyhooks::stocks(&db,item).await.unwrap() {
        let mut expected=stock_before.iter().find(|old|old.type_id==stock.type_id).unwrap().clone();
        if let Some(definition)=planet.reagents.iter().find(|definition|definition.type_id==stock.type_id) {
            service::production::advance(&mut expected,definition,after.settled_at-before[0].settled_at).unwrap();
        }
        assert_eq!(stock,expected,"disabled restart must preserve both exact credits and only add current-definition elapsed production");
    }
    let (sender,_receiver)=tokio::sync::mpsc::unbounded_channel();
    let location=infinity_storage::dao::characters::ship::current(&db,character).await.unwrap().unwrap();
    assert_eq!(location.corporation,corporation);assert_eq!(location.system,Some(system));
    world.register_pilot(character,sender);
    world.set_online_session(character,Some(infinity_core::session::OnlineSession { corp_account_key: None,
        character_id:character,user_id:Some(account),session_id:character,ship_id:location.ship,station_id:location.station,
        system_id:location.system,corporation_id:Some(location.corporation),alliance_id:location.alliance,faction_id:None,fleet_id:None,role:0,corporation_role:0,
    }));
    let config=std::sync::Arc::new(config);
    let gateway=crate::gateway::Gateway::new(db.clone(),world.clone(),config.clone());
    crate::gateway::skyhooks::tests::disabled_player_reads(&gateway,account,character,item,corporation,system).await;
    use infinity_service::{call::{Call,CallError},values::value_field};
    use marshal::Value;
    let login=crate::handshake::Login {user_id:account,user_name:"skyhook-restart".into(),role:0,
        client_id:character,session_id:character,language_id:"EN".into()};
    let (_listener,_peer,mut client)=crate::services::tests::connected_client(db.clone(),sde.clone(),world.clone(),config,login).await;
    client.session.apply(vec![("charid",Value::Int(character)),("corpid",Value::Int(corporation)),
        ("solarsystemid",Value::Int(system)),("shipid",location.ship.map_or(Value::None,Value::Int)),
        ("stationid",location.station.map_or(Value::None,Value::Int))]);
    let kwargs=Value::None;
    let params=Value::Int(system);
    let browser=crate::services::dispatch(&mut client,&Call { request: None,service:"colonyResourcesMgr",method:"GetMyCorporationSkyhooks",
        args:&[],kwargs:&kwargs,bound:false,bind_params:None}).await.unwrap();
    let Value::List(rows)=browser else {panic!("legacy corporation browser must return its actual item rows")};
    assert!(rows.iter().any(|row|value_field(row,"skyhookID")==Some(&Value::Int(item))
        && value_field(row,"solarSystemID")==Some(&Value::Int(system))));
    let stored=skyhooks::settings::read(&db,item).await.unwrap().unwrap();
    let args=[Value::Int(item)];
    let settings=crate::services::dispatch(&mut client,&Call { request: None,service:"planetOrbitalRegistryBroker",method:"GetSettingsInfo",
        args:&args,kwargs:&kwargs,bound:true,bind_params:Some(&params)}).await.unwrap();
    let Value::Tuple(fields)=settings else {panic!("legacy orbital settings must return their six consumer fields")};
    assert_eq!(fields.len(),6);
    assert_eq!(fields[0],Value::Int(stored.reinforce_hour));
    for (key,rate) in ["corporation","alliance","standingHorrible","standingBad","standingNeutral","standingGood","standingHigh"].into_iter().zip(stored.tax_rates) {
        assert_eq!(value_field(&fields[1],key),Some(&rate.map_or(Value::None,Value::Float)));
    }
    assert_eq!(&fields[2..],&[Value::Float(stored.standing),Value::Bool(stored.allow_alliance),
        Value::Bool(stored.allow_standings),stored.take_acl.map_or(Value::None,Value::Int)]);
    let tax=crate::services::dispatch(&mut client,&Call { request: None,service:"planetOrbitalRegistryBroker",method:"GetTaxRate",
        args:&args,kwargs:&kwargs,bound:true,bind_params:Some(&params)}).await.unwrap();
    assert_eq!(tax,stored.tax_rates[0].map_or(Value::None,Value::Float),"the real owner receives its corporation tax band");
    let owners=[character,corporation];
    let fingerprint=crate::services::tests::fixture::market_fingerprint(&db,&owners,&owners).await.unwrap();
    let stock=skyhooks::stocks(&db,item).await.unwrap();
    let row=skyhooks::read(&db,item).await.unwrap().unwrap();
    let mutation=[Value::List(vec![Value::Int(item)])];
    assert!(matches!(crate::services::dispatch(&mut client,&Call { request: None,service:"sovMgr",method:"DestroySkyhooks",
        args:&mutation,kwargs:&kwargs,bound:true,bind_params:Some(&params)}).await,
        Err(CallError::Internal(error)) if error.to_string()=="sovereignty content unavailable"));
    assert_eq!(crate::services::tests::fixture::market_fingerprint(&db,&owners,&owners).await.unwrap(),fingerprint);
    assert_eq!(skyhooks::stocks(&db,item).await.unwrap(),stock);
    let unchanged=skyhooks::read(&db,item).await.unwrap().unwrap();
    assert_eq!((unchanged.revision,unchanged.corporation_id,unchanged.active,unchanged.state,unchanged.silo_id),
        (row.revision,row.corporation_id,row.active,row.state,row.silo_id));
    let unchanged=skyhooks::settings::read(&db,item).await.unwrap().unwrap();
    assert_eq!((unchanged.item_id,unchanged.reinforce_hour,unchanged.tax_rates,unchanged.standing,unchanged.allow_alliance,unchanged.allow_standings,unchanged.take_acl),
        (stored.item_id,stored.reinforce_hour,stored.tax_rates,stored.standing,stored.allow_alliance,stored.allow_standings,stored.take_acl));
    let resources=Resources {db,sde,world};
    assert!(service::storage::modify(resources.clone(),infinity_service::identity::Identity {char_id:character,ship_id:None,corp_id:corporation,station_id:None,system_id:Some(system)},item,Vec::new()).await.is_err(),"disabled new administration must not succeed");
}
