//! Independent short acceptance phases. Every initial row precedes normal cold load.
//! The siege starts from a saved damaged phase, not a claim to clear full 500k HP.
use super::{Fixture,initial,combat,session,capture,flow,service};
use infinity_storage::dao::mercenary_dens;
use serde::{Serialize,Deserialize};
use std::sync::Arc;

async fn claim(f:&Fixture,sites:&[&initial::ColdSite]) {
    let systems:Vec<_>=sites.iter().map(|site|site.parent.system_id).collect();
    super::super::workforce_flow::scene::claimed_at(f,&systems,
        sites[0].saved_at-infinity_core::consts::FILETIME_DAY*2).await;
    crate::services::skyhooks::recovery::restore(&f.resources.db,&f.resources.sde,&f.resources.world).await.unwrap();
    for system in systems {assert!(f.resources.world.with(system,|_|()).await.is_none());}
}
async fn omega(f:&Fixture) {
    let grade=infinity_storage::dao::accounts::subscriptions::by_user(&f.resources.db,f.ids.account).await.unwrap();
    assert!(infinity_storage::dao::accounts::subscriptions::set_grade(&f.resources.db,f.ids.account,
        infinity_service::subscriptions::OMEGA,None,None,grade.revision).await.unwrap());
}
pub(super) async fn repair_and_loss(f:&Fixture) {
    let (mut c,_peer,mut events)=session::connect(f,0).await;
    let (mut other,_other_peer,_other_events)=session::connect(f,1).await;
    let (mut hostile,_hostile_peer,_hostile_events)=session::connect(f,2).await;
    omega(f).await;
    let (_,repair)=combat::repair_ship(f,&mut c).await;
    let site=initial::site(f,&[]).await;claim(f,&[&site]).await;
    let historical=initial::historical(f,&site).await;
    service::recovery::recover_all(&f.resources.db,&f.resources.sde,&f.resources.world).await.unwrap();
    let mut capture=capture::Capture::phase("short-repair/");
    combat::orphan_extract_and_die(f,&mut c,&mut capture,historical.orphan,&mut events,repair).await;
    combat::produced_stock(f,&mut c,&mut capture,historical.producer).await;
    capture.save();
    c.leave_world().await.unwrap();other.leave_world().await.unwrap();hostile.leave_world().await.unwrap();
    combat::restart_child(f).await;
}
const REINFORCED_ENV:&str="INFINITY_DEN_REINFORCED_RESTART";
const CHILD:&str="services::sovereignty::tests::integration::mercenary_den_economy::reinforced_den_restart_preserves_calendar";
#[derive(Serialize,Deserialize)]
struct Saved {item:i64,system:i64,owner:i64,until:i64,development:i64,anarchy:i64,ordinal:i64,stock:i64,notifications:i64}
pub(super) async fn reinforcement(f:&Fixture) {
    let (mut c,_peer,_events)=session::connect(f,0).await;
    let (mut other,_other_peer,_other_events)=session::connect(f,1).await;
    let (mut hostile,_hostile_peer,_hostile_events)=session::connect(f,2).await;
    omega(f).await;let (loadout,_)=combat::warship(f,&mut c).await;
    let site=initial::site(f,&[]).await;
    let producing_site=initial::site(f,&[site.parent.system_id]).await;
    claim(f,&[&site,&producing_site]).await;
    let item=initial::siege_phase(f,&site,false).await;
    let producing=initial::siege_phase(f,&producing_site,true).await;
    service::recovery::recover_all(&f.resources.db,&f.resources.sde,&f.resources.world).await.unwrap();
    let produced=mercenary_dens::get(&f.resources.db,producing).await.unwrap().unwrap();
    assert!(produced.reinforced&&produced.evolution_paused_at.is_some()&&produced.production_paused_at.is_none());
    assert_eq!((produced.development,produced.anarchy),(100,100));
    assert!(produced.production_ordinal>=2&&produced.infomorphs>0,"normal durable recovery produces stock while reinforced evolution stays paused");
    let mut capture=capture::Capture::phase("short-reinforcement/");
    let mut stream=crate::gateway::tests::notice_stream(&f.resources.world,[7;16],f.ids.characters[0],4096);
    combat::historical_reinforcement(f,&mut c,item,&loadout,&mut capture).await;
    flow::extraction(f,&mut c,&mut capture,item,1,false,"reinforced-extraction-refused").await;
    flow::events::notices(f,&mut capture,&mut stream.rx,"reinforced").await;
    combat::publish_definitions(f,&mut capture,&mut stream.rx).await;
    let row=mercenary_dens::get(&f.resources.db,item).await.unwrap().unwrap();
    let saved=Saved {item,system:row.system_id,owner:row.owner_id,until:row.reinforced_until.unwrap(),
        development:row.development,anarchy:row.anarchy,ordinal:row.production_ordinal,stock:row.infomorphs,
        notifications:combat::notification_count(&f.resources.db,row.owner_id).await};
    capture.save();
    c.leave_world().await.unwrap();other.leave_world().await.unwrap();hostile.leave_world().await.unwrap();
    f.resources.world.quiesce_loaded().await;
    let status=std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact",CHILD,"--ignored","--test-threads=1","--nocapture"])
        .env(REINFORCED_ENV,serde_json::to_string(&saved).unwrap()).status().unwrap();
    assert!(status.success(),"fresh process preserves the actual paid reinforcement without replay notices or rewards");
}
pub(super) async fn restart() {
    let saved:Saved=serde_json::from_str(&std::env::var(REINFORCED_ENV).expect("parent-owned paid phase")).unwrap();
    crate::tests::init_config();let db=crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde=Arc::new(crate::sde::load(&db).await.unwrap());let world=crate::space::World::new(db.clone(),sde.clone(),16);
    let config=infinity_config::Config::load(std::mem::size_of::<crate::dao::mining_ledger::progress::ProgressLog>()).unwrap();
    crate::services::tests::fixture::start_content_host(&config,&db,&sde,&world).await;
    crate::services::sovereignty::recovery::recover(&crate::services::sovereignty::Resources {db:db.clone(),sde:sde.clone(),world:world.clone()}).await.unwrap();
    crate::services::skyhooks::recovery::restore(&db,&sde,&world).await.unwrap();
    service::recovery::recover_all(&db,&sde,&world).await.unwrap();
    crate::space::sovereignty::open(&world);
    world.system(saved.system).await.unwrap();
    let row=mercenary_dens::get(&db,saved.item).await.unwrap().unwrap();
    assert_eq!(row.reinforced_until,Some(saved.until));assert!(row.reinforced);
    assert!(row.evolution_paused_at.is_some()&&row.production_paused_at.is_none());
    assert_eq!((row.development,row.anarchy),(saved.development,saved.anarchy));
    assert!(row.production_ordinal>=saved.ordinal&&row.infomorphs>=saved.stock);
    assert!(world.with(saved.system,move |s|s.mercenary_den_immune(saved.item)).await.unwrap());
    assert_eq!(combat::notification_count(&db,saved.owner).await,saved.notifications);
}
