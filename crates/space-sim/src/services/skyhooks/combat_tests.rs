//! One dedicated-database exact: a legitimate saved hull-vulnerable orbital
//! enters normal restore, dies through actual combat, and stays dead on restart.
//! The factory seeds mutually consistent item conditions and lifecycle before
//! this actor has ever seen the orbital; no running row or clock is rewritten.
use super::{fixture::{Fixture,Ids},skyhook_fixture};
use crate::{services::{skyhooks::{self as service,model::Resources},combat::damage::{self,DamageSource}},space::World};
use infinity_storage::dao::{skyhooks,items::{self,loading::ItemQuery,persistent_debris},killmails};
use std::{collections::BTreeMap,sync::{Arc,OnceLock}};
use serde::{Serialize,Deserialize};

const CHILD_TEST:&str="services::sovereignty::tests::integration::skyhook_combat_restart_no_resurrection";
const STATE_ENV:&str="INFINITY_SKYHOOK_COMBAT_RESTART_STATE";
#[derive(Serialize,Deserialize)]
struct Restart {
    system:i64,item:i64,silo:Option<i64>,root:i64,killmail:i64,owner:i64,attacker:i64,attacker_corp:i64,
    amounts:BTreeMap<i64,i64>,
    repaired:i64,
}
static RESTART:OnceLock<Restart>=OnceLock::new();
static SOURCE_ITEM:OnceLock<i64>=OnceLock::new();

async fn assert_persistent(resources:&Resources,state:&Restart) {
    let db=&resources.db;
    assert!(skyhooks::read(db,state.item).await.unwrap().is_none());
    let ids:Vec<_>=std::iter::once(state.item).chain(state.silo).collect();
    assert!(items::loading::load_items(db,ItemQuery::Ids(&ids)).await.unwrap().is_empty(),"destroyed body and silo must both leave inventory");
    assert!(killmails::victim_exists(db,state.item).await.unwrap());
    let reports=killmails::list(db,killmails::Filter::AssetLosses,state.owner,None,10).await.unwrap();
    assert_eq!(reports.len(),1,"one real unpiloted asset kill report");
    let report=&reports[0];
    assert_eq!(report.kill_id,state.killmail);
    assert_eq!((report.victim_id,report.victim_corp_id),(state.owner,state.owner));
    assert_eq!(report.victim_ship_type,infinity_sde::space_components::skyhooks::TYPE_SKYHOOK);
    assert_eq!(report.victim_character_id,None);
    assert_eq!(report.report_kind,killmails::REPORT_UNPILOTED_ASSET);
    assert_eq!((report.final_char_id,report.final_corp_id),(Some(state.attacker),Some(state.attacker_corp)));
    assert!(report.damage_taken>0.0&&report.final_damage>0.0);
    let debris=persistent_debris::by_source(db,state.item).await.unwrap().unwrap();
    assert_eq!((debris.root,debris.killmail_id,debris.kind),(state.root,Some(state.killmail),persistent_debris::DebrisKind::Wreck));
    assert!(debris.expires_at>debris.created_at);
    let root=items::loading::load_items(db,ItemQuery::Id(state.root)).await.unwrap().pop().unwrap();
    assert_eq!((root.owner_id,root.location_id),(state.owner,state.system));
    let source=resources.sde.types.get(infinity_sde::space_components::skyhooks::TYPE_SKYHOOK).unwrap();
    assert_eq!(root.type_id,resources.sde.wrecks.get(source.type_id,source.group_id.unwrap(),source.race_id.unwrap_or(0)).unwrap());
    let cargo=items::loading::load_items(db,ItemQuery::Location(state.root)).await.unwrap();
    let mut amounts=BTreeMap::new();
    for item in cargo {
        assert_eq!((item.owner_id,item.location_id),(state.owner,state.root));
        *amounts.entry(i64::from(item.type_id)).or_insert(0)+=item.quantity;
    }
    assert_eq!(amounts,state.amounts,"all settled secure and surplus becomes real wreck cargo exactly once");
}

pub(super) async fn run(f:&Fixture) {
    let (resources,item)=skyhook_fixture::hull_vulnerable(f).await;
    let system=f.ids.systems[0];
    assert!(SOURCE_ITEM.set(item).is_ok());
    assert!(resources.world.with(system,move |s|s.skyhook_row(item).is_none()).await.unwrap(),"factory must not install or mutate an already-running orbital");
    service::recovery::restore(&resources.db,&resources.sde,&resources.world).await.unwrap();
    let before=skyhooks::read(&resources.db,item).await.unwrap().unwrap();
    let silo=before.silo_id;
    assert_eq!(before.state,"hull_vulnerable");assert!(before.active);assert_eq!(before.reinforced_until,None);
    let (position,hull,resonance)=resources.world.with(system,move |s| {
        let (max,mixed)=s.combat_health_scalars(item).unwrap();
        let health=[mixed[0],max[1]-mixed[1],max[2]-mixed[2]];
        assert_eq!(health,[0.0,0.0,1.0],"restored hull-vulnerable fixture has exactly one real hull HP");
        assert_eq!(s.skyhook_row(item).unwrap().state,"hull_vulnerable");
        let resonance=s.resident_fit(item,|fit,_|fit.dogma.value(infinity_dogma::Key::Ship,infinity_core::consts::dogma::ATTR_STRUCTURE_EM_DAMAGE_RESONANCE)).unwrap();
        (s.sample_position(item).unwrap(),health[2],resonance)
    }).await.unwrap();
    assert!(resonance.is_finite()&&resonance>0.0);
    f.install_pilot(0,0,position).await;
    let _online=skyhook_fixture::online(f,0);
    let (attacker,ship)=(f.ids.characters[0],f.ids.ships[0]);
    let reservation=resources.world.reserve_structure_access(system,crate::space::access::Target::Skyhook(item),attacker,ship,infinity_core::consts::DRONE_SCOOP_RANGE).await.unwrap();
    let command=crate::space::skyhooks::access_tests::navigation_prohibited(&resources,&f.identity(0)).await;
    drop(reservation);
    crate::space::skyhooks::access_tests::navigation_released(&resources,&f.identity(0),command).await;
    let weak=Arc::downgrade(&resources.world);
    let (attempt,ship_type)=resources.world.with(system,move |s| {
        let facts=s.prepare_combat_source(ship,None,None,None,infinity_service::facts::FactOrigin::Natural,
            crate::space::targeting::next_generation(),1,1,move |s|s.pilot_ball(attacker).is_some_and(|ball|ball.id==ship)).unwrap();
        (crate::services::effects::space_source::PreparedCombatAttempt::new(facts,weak,system),s.ball(ship).unwrap().type_id)
    }).await.unwrap();
    let stocks=skyhooks::stocks(&resources.db,item).await.unwrap();assert!(!stocks.is_empty());
    let source=DamageSource{attacker_id:Some(attacker),source_ship_id:Some(ship),source_ship_type:Some(ship_type),facts:Some(attempt.facts()),..Default::default()};
    let outcome=damage::apply_damage_guarded(&resources.db,&resources.world,system,item,[hull/resonance*2.0,0.0,0.0,0.0],source,false,
        move |s|s.skyhook_row(item).is_some_and(|row|row.state=="hull_vulnerable")).await.unwrap().unwrap();
    drop(attempt);
    assert!(outcome.lethal,"normal typed damage must reach first-lethal and its real awaited worker");
    let debris=persistent_debris::by_source(&resources.db,item).await.unwrap().unwrap();
    let definitions=service::production::current().unwrap();
    let planet=definitions.resources.planets.iter().find(|planet|planet.planet==before.planet_id).unwrap();
    let mut amounts=BTreeMap::new();
    for mut stock in stocks {
        let reagent=planet.reagents.iter().find(|reagent|reagent.type_id==stock.type_id).unwrap();
        service::production::advance(&mut stock,reagent,debris.created_at-before.settled_at).unwrap();
        if stock.secure+stock.surplus>0 {amounts.insert(stock.type_id,stock.secure+stock.surplus);}
    }
    let repaired=repair_cold(f).await;
    let state=Restart{system,item,silo,root:debris.root,killmail:debris.killmail_id.unwrap(),owner:f.ids.corps[2],attacker,attacker_corp:f.ids.corps[0],amounts,repaired};
    assert_persistent(&resources,&state).await;
    resources.world.with(system,move |s| {
        assert!(!s.contains(item));assert!(silo.is_none_or(|id|!s.contains(id)));
        assert!(s.skyhook_row(item).is_none());assert!(s.contains(debris.root));
    }).await.unwrap();
    assert!(RESTART.set(state).is_ok());
}

pub(super) fn run_child(_ids:Ids) {
    let state=serde_json::to_string(RESTART.get().expect("successful combat exact records its committed loss")).unwrap();
    let result=std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact",CHILD_TEST,"--ignored","--test-threads=1","--nocapture"])
        .env(STATE_ENV,state).status().expect("start real combat restart process");
    assert!(result.success(),"combat restart stage failed: {result}");
}

pub(super) async fn restart() {
    let state:Restart=serde_json::from_str(&std::env::var(STATE_ENV).expect("run only as the combat exact child")).unwrap();
    crate::tests::init_config();
    let db=crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde=Arc::new(crate::sde::load(&db).await.unwrap());
    let world=World::new(db.clone(),sde.clone(),16);
    let chat=crate::chat::Hub::new("test",db.clone(),world.clone());
    let mut config=infinity_config::Config::load(std::mem::size_of::<crate::dao::mining_ledger::progress::ProgressLog>()).unwrap();
    config.lua.enabled=true;
    crate::lua::initialize_content(&config.lua,&db,&sde).await.unwrap();
    crate::lua::start(&config,&db,&sde,&world,&chat).await.unwrap();
    crate::services::sovereignty::recovery::recover(&crate::services::sovereignty::Resources{db:db.clone(),sde:sde.clone(),world:world.clone()}).await.unwrap();
    crate::space::sovereignty::open(&world);
    service::recovery::restore(&db,&sde,&world).await.unwrap();
    world.system(state.system).await.unwrap();
    let resources=Resources{db,sde,world};
    assert_persistent(&resources,&state).await;
    resources.world.with(state.system,move |s| {
        assert!(s.skyhook_row(state.item).is_none());assert!(!s.contains(state.item));
        assert!(state.silo.is_none_or(|id|!s.contains(id)));assert!(s.contains(state.root),"native persistent debris survives the same restart");
        let snapshot=s.combat_condition_snapshot(state.repaired).unwrap();
        let condition=snapshot.single().unwrap();
        assert_eq!(condition.now[1..],condition.stats.max[1..],"repair armor/hull survives restart after a later real shield hit");
        assert!(condition.now[0]<condition.stats.max[0],"later damage remains effective");
    }).await.unwrap();
}

/// Retain the original source across success/failure, resolve its actual debris
/// before removing it, and leave all remaining fixture cleanup to the runner.
pub(super) async fn cleanup(ids:Ids)->anyhow::Result<()> {
    if ids.account==0 {return Ok(());}
    let Some(&item)=SOURCE_ITEM.get() else {return Ok(());};
    let db=crate::db::Db::connect(&crate::tests::database::test_database()).await?;
    db.transaction(|tx,_:&mut ()|Box::pin(async move {
        if let Some(meta)=persistent_debris::by_source(tx,item).await? {
            crate::scheduler::cancel(tx,&crate::services::inventory::persistent_debris::job(meta.root,meta.expires_at).id).await?;
            items::inventory::delete(tx,meta.root).await?;
            if let Some(killmail)=meta.killmail_id {killmails::testing::delete_for_source(tx,item,killmail).await?;}
        }
        Ok::<_,infinity_storage::Error>(())
    }),|(),()|async {Ok(())}).await?;
    Ok(())
}

/// Restore a legitimately overdue initial repair while cold, then read it in
/// another World before any snapshot has had an opportunity to save actor HP.
async fn repair_cold(f:&Fixture)->i64 {
    let (resources,item)=skyhook_fixture::repair_due(f).await;
    let system=f.ids.systems[0];
    let cold=World::new(resources.db.clone(),resources.sde.clone(),16);
    service::recovery::restore(&resources.db,&resources.sde,&cold).await.unwrap();
    assert!(cold.with(system,|_|()).await.is_none(),"cold repair must not load a system");
    let repaired=skyhooks::read(&resources.db,item).await.unwrap().unwrap();
    assert_eq!(repaired.repair_at,None);assert_eq!([repaired.shield,repaired.armor,repaired.hull],[1.0;3]);
    let loaded=World::new(resources.db.clone(),resources.sde.clone(),16);
    crate::services::sovereignty::recovery::recover(&crate::services::sovereignty::Resources{
        db:resources.db.clone(),sde:resources.sde.clone(),world:loaded.clone()}).await.unwrap();
    crate::space::sovereignty::open(&loaded);
    loaded.system(system).await.unwrap();
    loaded.with(system,move |s| {
        let snapshot=s.combat_condition_snapshot(item).unwrap();
        let condition=snapshot.single().unwrap();
        assert_eq!(condition.now,condition.stats.max,"all repaired HP is durable before the first cold actor load");
        assert_eq!(s.ball(item).unwrap().health,[1.0;3]);
    }).await.unwrap();
    let attacker=f.ids.characters[0];let ship=f.ids.ships[0];
    let row=items::space_ships::FreeShip{item_id:ship,type_id:resources.world.ball(system,ship).await.unwrap().type_id,
        owner_id:attacker,corporation_id:f.ids.corps[0],alliance_id:f.ids.alliances[0],pos:[repaired.x,repaired.y,repaired.z]};
    let mut prepared=crate::services::ship::balls::piloted(&resources.db,resources.sde.clone(),&row,attacker,0.0).await.unwrap();
    let law=crate::services::crimewatch::law::LawCold::acquire(&loaded).await;
    crate::services::ship::balls::bind_law(&mut prepared,&loaded,&law).await.unwrap();
    loaded.with(system,move |s|prepared.install(s,|s,ball|s.add_ship(ball))).await.unwrap();
    drop(law);
    let weak=Arc::downgrade(&loaded);
    let attempt=loaded.with(system,move |s| {
        let facts=s.prepare_combat_source(ship,None,None,None,infinity_service::facts::FactOrigin::Natural,
            crate::space::targeting::next_generation(),1,1,|_|true).unwrap();
        crate::services::effects::space_source::PreparedCombatAttempt::new(facts,weak,system)
    }).await.unwrap();
    let source=DamageSource{attacker_id:Some(attacker),source_ship_id:Some(ship),facts:Some(attempt.facts()),..Default::default()};
    let hit=damage::apply_damage_guarded(&resources.db,&loaded,system,item,[1.0;4],source,false,|_|true).await.unwrap().unwrap();
    assert!(hit.dealt>0.0&&!hit.lethal);drop(attempt);
    // Wait for the actual first-hit lifecycle transaction, not a 30s snapshot.
    loop {
        if skyhooks::read(&resources.db,item).await.unwrap().unwrap().repair_at.is_some() {break;}
        assert!(loaded.after(system,100).await);
    }
    item
}
