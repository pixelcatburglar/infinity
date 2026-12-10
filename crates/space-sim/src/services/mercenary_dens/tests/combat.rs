//! Paid fitted-weapon reinforcement and shared-condition historical loss.
//! The completed initial siege is separate from the real default-duration launch;
//! no live lifecycle timestamps, HP or stock are rewritten to shorten a fight.
use super::{Fixture,service,native,capture,flow,session};
use crate::services::{tests::fixture::combat as equipment,combat::damage};
use infinity_storage::dao::{mercenary_dens,items::{self,loading::ItemQuery,persistent_debris},killmails};
use infinity_core::{consts::FILETIME_SECOND,time::filetime_now};
use marshal::Value;
use serde::{Serialize,Deserialize};
use std::sync::Arc;
#[path="loadout.rs"]
mod siege;

async fn park(f:&Fixture,c:&mut crate::client::Client,item:i64)->i64 {
    let system=mercenary_dens::get(&f.resources.db,item).await.unwrap().unwrap().system_id;
    f.resources.world.system(system).await.unwrap();
    let position=f.resources.world.ball(system,item).await.unwrap();
    let ship=c.session.int("shipid").unwrap();
    let offset=f64::from(position.radius)+f.resources.world.ball(c.session.int("solarsystemid2").unwrap(),ship).await.unwrap().radius as f64+50.0;
    let target=[position.pos[0]+offset,position.pos[1],position.pos[2]];
    session::place(f,c,system,target).await;
    assert!(f.resources.world.after(system,200).await);system
}
pub(super) async fn warship(f:&Fixture,c:&mut crate::client::Client)->(equipment::Loadout,(i64,i32)) {
    vessel(f,c,true).await
}
pub(super) async fn repair_ship(f:&Fixture,c:&mut crate::client::Client)->(equipment::Loadout,(i64,i32)) {
    vessel(f,c,false).await
}
async fn vessel(f:&Fixture,c:&mut crate::client::Client,siege_fit:bool)->(equipment::Loadout,(i64,i32)) {
    // Fit and really board before the new cold condition's clock starts.
    let system=c.session.int("solarsystemid2").unwrap();let old=c.session.int("shipid").unwrap();
    let original=f.resources.world.with(system,move |s|s.sampled_ball(old)).await.flatten().unwrap();
    // Initial fixture pilots share a cluster. Park the actual old hull clear
    // of it before fitting, then derive boarding clearance from both radii.
    session::place(f,c,system,[original.pos[0]+100_000.0,original.pos[1],original.pos[2]]).await;
    let base=f.resources.world.with(system,move |s|s.sampled_ball(old)).await.flatten().unwrap();
    let type_id=equipment::named(&f.resources.sde,if siege_fit {"Raven Navy Issue"}else{"Caracal Navy Issue"});
    let radius=f64::from(f.resources.sde.types.get(type_id).unwrap().radius.unwrap());
    let position=[base.pos[0]+f64::from(base.radius)+radius+1000.0,base.pos[1],base.pos[2]];
    let repair_type=equipment::named(&f.resources.sde,"Large Remote Shield Booster II");
    let sde=f.resources.sde.clone();let owner=c.session.int("charid").unwrap();
    let (ship,loadout,repair)=f.resources.db.transaction(|tx,_:&mut ()| {let sde=sde.clone();Box::pin(async move {
        let ship=items::creation::positioned(tx,type_id,owner,system,position).await.map_err(infinity_service::call::db_err)?;
        items::ship_assembly::begin_new(tx,&[ship]).await.map_err(infinity_service::call::db_err)?;
        let loadout=if siege_fit {siege::fit(tx,&sde,owner,ship).await?}
            else {equipment::equip_loadout(tx,&sde,owner,ship,None,equipment::Profile::Missile).await?};
        let repair=equipment::equip_type(tx,&sde,owner,ship,None,repair_type,&[]).await?;
        Ok::<_,infinity_service::call::CallError>((ship,loadout,repair))
    })},|v,()|async {Ok(v)}).await.unwrap();
    let free=items::space_ships::FreeShip {item_id:ship,type_id,owner_id:owner,corporation_id:c.session.int("corpid").unwrap(),alliance_id:c.session.int("allianceid").unwrap_or(-1),pos:position};
    let mut prepared=crate::services::ship::balls::unpiloted(&f.resources.db,f.resources.sde.clone(),&free).await.unwrap();
    let cold=crate::services::crimewatch::law::LawCold::acquire(&f.resources.world).await;
    crate::services::ship::balls::bind_law(&mut prepared,&f.resources.world,&cold).await.unwrap();
    f.resources.world.with(system,move |s|prepared.install(s,|s,b|s.add_persistent_ship(b))).await.unwrap();drop(cold);
    // A genuine logout/reselection arms the ordinary ten-second ship-change
    // fence. Wait on its actual actor authority rather than advancing a clock.
    let character=c.session.int("charid").unwrap();let sid=c.session.sid;
    tokio::time::timeout(std::time::Duration::from_secs(15),async {
        loop {
            let now=filetime_now();
            if f.resources.world.with(system,move |s|s.ship_change_ready(character,sid,now)).await.unwrap() {break}
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        }
    }).await.expect("real post-selection ship-change readiness");
    let params=Value::tuple([Value::Int(system),Value::Int(infinity_core::consts::GROUP_SOLAR_SYSTEM)]);
    let boarded=native::call(c,"ship","Board",&[Value::Int(ship),Value::Int(old)],true,Some(&params),&Value::None).await;
    if let Err(error)=&boarded {
        let client=infinity_core::session::OnlineSession::from_session(&c.session);
        let online=f.resources.world.online_session(character);
        let geometry=f.resources.world.with(system,move |s| {
            let old_ball=s.sampled_ball(old);let target_ball=s.sampled_ball(ship);
            let gap=old_ball.as_ref().zip(target_ball.as_ref()).map(|(old,target)|
                crate::space::dist(old.pos,target.pos)-f64::from(old.radius)-f64::from(target.radius));
            let old_geometry=old_ball.as_ref().map(|ball|(ball.type_id,ball.pos,ball.radius,ball.vel,ball.mode,ball.cloak,ball.interactive));
            let target_geometry=target_ball.as_ref().map(|ball|(ball.type_id,ball.pos,ball.radius,ball.vel,ball.mode,ball.cloak,ball.interactive));
            (s.authorize_board(character,old,ship,6500.0).map(|_|()),old_geometry,target_geometry,gap,
                s.persistent_generation(old),s.persistent_generation(ship))
        }).await;
        eprintln!("den Board actual authorization/old_ball/target_ball/surface_gap/generations={geometry:?}");
        eprintln!("den Board refusal {error:?}: user={} role={} sid={sid} system={system} target={ship} context={old} client={client:?} online={online:?}",c.login.user_id,c.login.role);
    }
    boarded.unwrap();
    assert_eq!(c.session.int("shipid"),Some(ship));
    let effect=f.resources.sde.types.get(repair_type).unwrap().effects().iter().find(|e|
        matches!(crate::services::effects::registry::kind(&f.resources.sde,e.effect_id),Some(crate::services::effects::EffectKind::RemoteRepair {layer:0}))).unwrap().effect_id;
    (loadout,(repair,effect))
}

pub(super) async fn orphan_extract_and_die(f:&Fixture,c:&mut crate::client::Client,capture:&mut capture::Capture,item:i64,
    pilot_events:&mut tokio::sync::mpsc::UnboundedReceiver<(String,Vec<Value>)>,repair:(i64,i32)) {
    let before=mercenary_dens::get(&f.resources.db,item).await.unwrap().unwrap();
    assert!(before.orphaned&&!before.enabled&&before.reinforced&&before.reinforced_until.is_none());
    assert_eq!(before.infomorphs,17,"the orphan's historical saved stock is not this run's production proof");
    let system=before.system_id;f.resources.world.system(system).await.unwrap();
    let ball=f.resources.world.ball(system,item).await.unwrap();
    let (max,current)=f.resources.world.with(system,move |s|s.combat_health_scalars(item).unwrap()).await.unwrap();
    assert!(max[0]>0.0&&current[0]<max[0]*0.5,"normal cold load retains the saved under-half shield condition");
    session::place(f,c,system,[ball.pos[0]+f64::from(ball.radius)+1000.0,ball.pos[1],ball.pos[2]]).await;
    park(f,c,item).await;
    flow::extraction(f,c,capture,item,7,false,"historical-under-half-shield-refused").await;
    let (scene_tx,scene_rx)=tokio::sync::mpsc::unbounded_channel();
    let observer=item;
    f.resources.world.observe(system,observer,c.session.int("shipid").unwrap(),scene_tx).await.unwrap();
    let snapshot=flow::events::Snapshot::at(&before,filetime_now());
    let mut scene=flow::events::Scene::new(system,scene_rx);
    scene.capture(f,capture,std::slice::from_ref(&snapshot),"historical-before-repair").await;
    let (condition_before,before_sampled_at)=f.resources.world.with(system,move |s| {
        let snapshot=s.combat_condition_snapshot(item).unwrap();
        (snapshot.single().unwrap().clone(),snapshot.sampled_at)
    }).await.unwrap();
    assert!(condition_before.now[0]<condition_before.stats.max[0]*0.5,"cold entry leaves a real refusal window before repair");
    let ship=c.session.int("shipid").unwrap();let activation_started=filetime_now();
    let name=equipment::lock_and_start(c,repair,item,100).await.expect("original repair target remains present");
    assert!(crate::services::combat::active_modules().contains(&repair.0),"the actual repair module activation must be live");
    let (condition_after,after_sampled_at,ready_wall,ready_max,ready_shield)=tokio::time::timeout(std::time::Duration::from_secs(240),async {
        loop {
            let ready=f.resources.world.with(system,move |s| {
                let wall=filetime_now();let (max,current)=s.combat_health_scalars(item).unwrap();
                (current[0]>max[0]*0.5).then(|| {
                    let snapshot=s.combat_condition_snapshot(item).unwrap();
                    (snapshot.single().unwrap().clone(),snapshot.sampled_at,wall,max[0],current[0])
                })
            }).await.unwrap();
            if let Some(condition)=ready {break condition;}
            assert!(f.resources.world.after(system,100).await);
        }
    }).await.expect("paid remote shield cycles cross the actual strict half-shield threshold");
    let elapsed=condition_after.shield_at.saturating_sub(condition_before.shield_at).max(0) as f64/FILETIME_SECOND as f64;
    let natural=crate::services::combat::groups_health::recharge(condition_before.now[0],condition_before.stats.max[0],
        condition_before.stats.shield_tau_ms,elapsed);
    // This newly boarded Navy has no weapon activation yet. Bind the actual
    // capacitor debit to this repair activation's owner/ship/time window.
    let mut paid=false;let mut cap_debits=Vec::new();
    while let Ok((event,args))=pilot_events.try_recv() {
        if event!="OnModuleAttributeChanges" {continue;}
        for change in args[0].items().unwrap() {
            let fields=change.items().unwrap();
            let Some(at)=fields[4].as_int() else {continue;};
            if fields[1].as_int()!=Some(f.ids.characters[0])||fields[2].as_int()!=Some(ship)
                ||fields[3].as_int()!=Some(i64::from(infinity_core::consts::dogma::ATTR_CHARGE))
                ||at<activation_started||at>ready_wall {continue;}
            let (Value::Float(new),Value::Float(old))=(&fields[5],&fields[6]) else {panic!("actual capacitor change scalars")};
            if new<old {
                let in_raw_anchor=at<=condition_after.shield_at;
                cap_debits.push((at,*old,*new,in_raw_anchor));paid|=in_raw_anchor;
            }
        }
    }
    let repair_active=crate::services::combat::active_modules().contains(&repair.0);
    eprintln!("den actual repair module={repair:?} active={repair_active} activation={activation_started} before_raw={}/{} anchor={} sampled={} after_raw={}/{} anchor={} sampled={} ready_scalar={ready_shield}/{ready_max} ready_wall={ready_wall} tau_ms={} raw_elapsed_s={elapsed} natural_at_raw_anchor={natural} cap_debits={cap_debits:?}",
        condition_before.now[0],condition_before.stats.max[0],condition_before.shield_at,before_sampled_at,
        condition_after.now[0],condition_after.stats.max[0],condition_after.shield_at,after_sampled_at,condition_before.stats.shield_tau_ms);
    assert!(natural<=condition_before.stats.max[0]*0.5&&condition_after.now[0]>natural,
        "actual paid repair, not passive recharge alone, must permit extraction: before={condition_before:?} sampled={before_sampled_at} after={condition_after:?} sampled={after_sampled_at} ready={ready_shield}/{ready_max}@{ready_wall} elapsed={elapsed} natural={natural} repair={repair:?} active={repair_active} cap_debits={cap_debits:?}");
    assert!(paid,"the repair activation must settle a real capacitor debit");
    if crate::services::combat::active_modules().contains(&repair.0) {
        equipment::dogma(c,"Deactivate",&[Value::Int(repair.0),Value::str(name)]).await.unwrap();
    }
    flow::extraction(f,c,capture,item,7,true,"orphan-stock-extraction-success").await;
    flow::extraction(f,c,capture,item,before.infomorphs,false,"insufficient-stock-refused").await;
    let remaining=mercenary_dens::get(&f.resources.db,item).await.unwrap().unwrap().infomorphs;
    let ship=c.session.int("shipid").unwrap();let attacker=f.ids.characters[0];let world=f.resources.world.clone();
    let weak=Arc::downgrade(&world);
    let (attempt,ship_type,raw)=world.with(system,move |s| {
        let facts=s.prepare_combat_source(ship,None,None,None,infinity_service::facts::FactOrigin::Natural,
            crate::space::targeting::next_generation(),1,1,move |s|s.pilot_ball(attacker).is_some_and(|b|b.id==ship)).unwrap();
        let (max,_)=s.combat_health_scalars(item).unwrap();
        let resonance=s.resident_fit(item,|fit,_|[infinity_core::consts::dogma::ATTR_SHIELD_EM_DAMAGE_RESONANCE,
            infinity_core::consts::dogma::ATTR_ARMOR_EM_DAMAGE_RESONANCE,infinity_core::consts::dogma::ATTR_STRUCTURE_EM_DAMAGE_RESONANCE]
            .into_iter().map(|a|fit.dogma.value(infinity_dogma::Key::Ship,a)).fold(f64::INFINITY,f64::min)).unwrap();
        (crate::services::effects::space_source::PreparedCombatAttempt::new(facts,weak,system),s.ball(ship).unwrap().type_id,
            max.iter().sum::<f64>()/resonance*10.0)
    }).await.unwrap();
    let source=damage::DamageSource {attacker_id:Some(attacker),source_ship_id:Some(ship),source_ship_type:Some(ship_type),facts:Some(attempt.facts()),..Default::default()};
    let outcome=damage::apply_damage_guarded(&f.resources.db,&world,system,item,[raw,0.0,0.0,0.0],source,false,
        move |s|s.mercenary_den(item).is_some_and(|r|r.reinforced_until.is_none())).await.unwrap().unwrap();drop(attempt);
    assert!(outcome.lethal);assert!(mercenary_dens::get(&f.resources.db,item).await.unwrap().is_none());
    let debris=persistent_debris::by_source(&f.resources.db,item).await.unwrap().unwrap();
    let cargo=items::loading::load_items(&f.resources.db,ItemQuery::Location(debris.root)).await.unwrap();
    let kind=service::production::current().unwrap().infomorph_type;
    let dropped=cargo.iter().filter(|r|r.type_id==kind).map(|r|r.quantity).sum::<i64>();
    assert!(dropped==0||dropped==remaining,"one actual inventory stack is dropped or destroyed, not per-unit rerolled");
    let reports=killmails::list(&f.resources.db,killmails::Filter::AssetLosses,attacker,None,10).await.unwrap();
    let report=reports.iter().find(|r|r.kill_id==debris.killmail_id.unwrap()).unwrap();
    assert_eq!(report.victim_id,attacker);assert_eq!(report.victim_character_id,None);
    assert_eq!(report.report_kind,killmails::REPORT_UNPILOTED_ASSET,"the personal asset report must not claim a pilot death");
    assert_eq!(report.victim_corp_id,f.ids.corps[0]);assert_eq!(report.victim_ship_type,before.type_id);
    assert_eq!(report.final_char_id,Some(attacker));
    assert!(report.blob.contains(&format!("<i t={kind} f={} s=0 d={dropped} x={} />",infinity_core::consts::FLAG_CARGO,remaining-dropped)),
        "the committed kill report must account for every settled unit as actually dropped or destroyed");
    flow::events::registration(capture,pilot_events,"historical-death",&[],None,Some(item));
    assert!(f.resources.world.after(system,1100).await);
    scene.capture(f,capture,std::slice::from_ref(&snapshot),"historical-death").await;
    f.resources.world.unobserve_wait(observer).await;
    let state=Restart {system,item,root:debris.root,killmail:debris.killmail_id.unwrap(),owner:attacker,
        quantity:dropped,notifications:notification_count(&f.resources.db,attacker).await};
    assert!(RESTART.set(state).is_ok());
}
const CHILD:&str="services::sovereignty::tests::integration::mercenary_den_economy::destroyed_den_restart_does_not_duplicate_loot_or_notifications";
const RESTART_ENV:&str="INFINITY_DEN_RESTART_STATE";
static RESTART:std::sync::OnceLock<Restart>=std::sync::OnceLock::new();
#[derive(Clone,Serialize,Deserialize)]
struct Restart {system:i64,item:i64,root:i64,killmail:i64,owner:i64,quantity:i64,notifications:i64}
pub(super) async fn notification_count(db:&crate::db::Db,owner:i64)->i64 {
    db.query_one("SELECT count(*)::bigint AS count FROM game.notifications WHERE receiver_id=$1",&[&owner]).await.unwrap().get("count")
}
pub(super) async fn restart_child(f:&Fixture) {
    let mut state=RESTART.get().unwrap().clone();
    state.notifications=notification_count(&f.resources.db,state.owner).await;
    f.resources.world.quiesce_loaded().await;
    let status=std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact",CHILD,"--ignored","--test-threads=1","--nocapture"])
        .env(RESTART_ENV,serde_json::to_string(&state).unwrap()).status().unwrap();
    assert!(status.success(),"fresh process must not resurrect or reward the destroyed den");
}
pub(super) async fn restart() {
    let state:Restart=serde_json::from_str(&std::env::var(RESTART_ENV).expect("parent-owned child state")).unwrap();
    crate::tests::init_config();let db=crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde=Arc::new(crate::sde::load(&db).await.unwrap());let world=crate::space::World::new(db.clone(),sde.clone(),16);
    let config=infinity_config::Config::load(std::mem::size_of::<crate::dao::mining_ledger::progress::ProgressLog>()).unwrap();
    crate::services::tests::fixture::start_content_host(&config,&db,&sde,&world).await;
    crate::services::sovereignty::recovery::recover(&crate::services::sovereignty::Resources {db:db.clone(),sde:sde.clone(),world:world.clone()}).await.unwrap();
    crate::services::skyhooks::recovery::restore(&db,&sde,&world).await.unwrap();
    service::recovery::recover_all(&db,&sde,&world).await.unwrap();
    crate::space::sovereignty::open(&world);
    world.system(state.system).await.unwrap();
    let policy=service::production::current().unwrap();
    for row in mercenary_dens::list(&db,None,Some(state.owner)).await.unwrap().into_iter().filter(|r|r.patrol_triggered) {
        let patrol=policy.patrols.iter().find(|r|r.den_type==row.type_id).unwrap();
        let roster:Vec<_>=patrol.ships.iter().map(|r|r.type_id).collect();
        world.system(row.system_id).await.unwrap();
        assert!(world.with(row.system_id,move |s|!s.balls().any(|b|roster.contains(&b.type_id)&&s.is_npc(b.id))).await.unwrap(),
            "cold recovery cannot replay a spent response group");
    }
    assert!(mercenary_dens::get(&db,state.item).await.unwrap().is_none());
    assert!(world.ball(state.system,state.item).await.is_none());
    let debris=persistent_debris::by_source(&db,state.item).await.unwrap().unwrap();
    assert_eq!((debris.root,debris.killmail_id),(state.root,Some(state.killmail)));
    let kind=service::production::current().unwrap().infomorph_type;
    let cargo=items::loading::load_items(&db,ItemQuery::Location(state.root)).await.unwrap();
    assert_eq!(cargo.iter().filter(|r|r.type_id==kind).map(|r|r.quantity).sum::<i64>(),state.quantity);
    assert_eq!(notification_count(&db,state.owner).await,state.notifications);
    assert_eq!(killmails::list(&db,killmails::Filter::AssetLosses,state.owner,None,10).await.unwrap().iter()
        .filter(|r|r.kill_id==state.killmail).count(),1);
}
/// This row was persisted with zero stock/ordinal. Only normal recovery has
/// generated these units; extraction uses the same actual Navy and cargo.
pub(super) async fn produced_stock(f:&Fixture,c:&mut crate::client::Client,capture:&mut capture::Capture,item:i64) {
    let generated=mercenary_dens::get(&f.resources.db,item).await.unwrap().unwrap();
    assert!(generated.enabled&&!generated.orphaned&&generated.production_ordinal>=2&&generated.infomorphs>0);
    park(f,c,item).await;
    flow::extraction(f,c,capture,item,1,true,"production-stock-extraction-success").await;
    let remaining=mercenary_dens::get(&f.resources.db,item).await.unwrap().unwrap().infomorphs;
    flow::extraction(f,c,capture,item,remaining+1,false,"production-stock-extraction-refused").await;
}

pub(super) async fn paid_reinforcement(f:&Fixture,c:&mut crate::client::Client,item:i64,loadout:&equipment::Loadout,capture:&mut capture::Capture) {
    reinforcement_phase(f,c,item,loadout,capture,1200).await
}
pub(super) async fn historical_reinforcement(f:&Fixture,c:&mut crate::client::Client,item:i64,loadout:&equipment::Loadout,capture:&mut capture::Capture) {
    reinforcement_phase(f,c,item,loadout,capture,90).await
}
async fn reinforcement_phase(f:&Fixture,c:&mut crate::client::Client,item:i64,loadout:&equipment::Loadout,capture:&mut capture::Capture,budget:u64) {
    let before=mercenary_dens::get(&f.resources.db,item).await.unwrap().unwrap();
    let system=park(f,c,item).await;
    let ship=c.session.int("shipid").unwrap();
    let (scene_tx,scene_rx)=tokio::sync::mpsc::unbounded_channel();
    f.resources.world.observe(system,item,ship,scene_tx).await.unwrap();
    let snapshot=flow::events::Snapshot::at(&before,filetime_now());
    let mut scene=flow::events::Scene::new(system,scene_rx);
    scene.capture(f,capture,std::slice::from_ref(&snapshot),"paid-before-fire").await;
    siege::audit(f,system,ship,item,loadout,budget).await;
    let ids:Arc<[i64]>=loadout.weapons.iter().map(|r|r.0).collect();
    let mut reloading=false;
    let start=filetime_now();let notifications=notification_count(&f.resources.db,before.owner_id).await;
    let attack=*f.resources.sde.space_components.mercenary_den(before.type_id).unwrap();
    let period=infinity_core::time::filetime_ticks_from_seconds(attack.frequency_seconds);
    let mut last_shield=f.resources.world.with(system,move |s|s.combat_health_scalars(item).unwrap().1[0]).await.unwrap();
    let mut first_notice:Option<(i64,f64)>=None;
    let mut cadence_proven=false;
    let mut names=Vec::new();
    for &weapon in &loadout.weapons {names.push(equipment::lock_and_start(c,weapon,item,100).await.expect("reinforcement target remains present"));}
    tokio::time::timeout(std::time::Duration::from_secs(budget),async {
        loop {
            let row=mercenary_dens::get(&f.resources.db,item).await.unwrap().unwrap();
            if row.reinforced_until.is_some() {break;}
            let shield=f.resources.world.with(system,move |s|s.combat_health_scalars(item).unwrap().1[0]).await.unwrap();
            if !cadence_proven&&shield<last_shield {
                let posted=infinity_storage::dao::mail::notifications(&f.resources.db,before.owner_id,
                    infinity_storage::dao::mail::NotificationFilter::After,0).await.unwrap().into_iter()
                    .filter(|n|n.type_id==287&&serde_json::from_str::<serde_json::Value>(&n.data).is_ok_and(|d|d["itemID"]==item)).collect::<Vec<_>>();
                if let Some((created,first_shield))=first_notice {
                    if shield<first_shield&&filetime_now()<created+period {
                        assert_eq!(posted.len(),1,"neighboring accepted weapon hits cannot create extra attack notices");
                        cadence_proven=true;
                    }
                }else if let Some(notice)=posted.first() {
                    assert_eq!(posted.len(),1,"the first paid volley queues only one durable attack notice");
                    let data:serde_json::Value=serde_json::from_str(&notice.data).unwrap();
                    assert!(data["shieldPercentage"].as_f64().unwrap()<=attack.shield_percent);
                    first_notice=Some((notice.created,shield));
                }
            }
            last_shield=shield;
            let weapons=ids.clone();
            let observed=f.resources.world.with(system,move |s| {
                let fitted=s.resident_fit(ship,|fit,_|weapons.iter().all(|id|
                    fit.dogma.source_type(infinity_dogma::Key::Module(*id)).is_some()))?;
                let live=s.pilot_ball(before.owner_id).is_some_and(|ball|ball.id==ship);
                let in_range=s.ball(ship).zip(s.ball(item)).is_some_and(|(source,target)| {
                    let now=s.now_ms();let (position,velocity)=source.state_at(now);
                    let gap=crate::space::dist(position,target.position_at(now))-f64::from(source.radius)-f64::from(target.radius);
                    (0.0..=2000.0).contains(&gap)&&crate::space::len(velocity)<0.1
                });
                Some((live&&fitted,in_range,weapons.iter().fold((true,true),|(ready,empty),id| {
                    let charged=s.loaded_effective(ship,*id).is_some_and(|(_,_,quantity,pending)|quantity>0&&!pending);
                    (ready&&charged,empty&&s.loaded_empty_proof(ship,*id))
                })))
            }).await.flatten().expect("the real selected siege ship and its fitted weapons must remain resident");
            let (live,in_range,(ready,empty))=observed;
            assert!(live,"reload observation cannot replace a missing pilot or fitted launcher");
            assert!(in_range,"a real stopped siege ship must stay in range; MODE_STOP alone is not zero velocity");
            if reloading&&ready {
                for ((module,_),name) in loadout.weapons.iter().zip(&names) {
                    equipment::dogma(c,"Activate",&[Value::Int(*module),Value::str(name),Value::Int(item),Value::Int(100)]).await.unwrap();
                }
                reloading=false;
            } else if !reloading&&empty&&{let active=crate::services::combat::active_modules();ids.iter().all(|id|!active.contains(id))} {
                equipment::reload_weapons(c,&ids).await;reloading=true;
            }
            assert!(f.resources.world.after(system,200).await);
        }
    }).await.expect("paid ordinary missiles must remove the real shield and enter reinforcement");
    assert!(cadence_proven,"one actual post-notice weapon hit must prove the native cadence admission");
    for ((module,_),name) in loadout.weapons.iter().zip(names) {
        equipment::dogma(c,"Deactivate",&[Value::Int(*module),Value::str(name)]).await.unwrap();
    }
    let row=mercenary_dens::get(&f.resources.db,item).await.unwrap().unwrap();
    let until=row.reinforced_until.unwrap();let now=filetime_now();let policy=service::production::current().unwrap();
    assert!((start+(policy.reinforcement_seconds-policy.jitter_seconds)*FILETIME_SECOND..=
        now+(policy.reinforcement_seconds+policy.jitter_seconds)*FILETIME_SECOND).contains(&until));
    assert!(row.evolution_paused_at.is_some());assert!(row.production_paused_at.is_none());
    let mut offline=row.clone();service::production::advance(&mut offline,row.production_at+policy.production_seconds*FILETIME_SECOND,&policy).unwrap();
    assert_eq!((offline.development,offline.anarchy),(row.development,row.anarchy));
    assert_eq!(offline.production_ordinal,row.production_ordinal+1);assert!(offline.infomorphs>row.infomorphs);
    assert!(notification_count(&f.resources.db,before.owner_id).await>=notifications+2);
    let notices=infinity_storage::dao::mail::notifications(&f.resources.db,before.owner_id,
        infinity_storage::dao::mail::NotificationFilter::After,0).await.unwrap();
    let actual:Vec<_>=notices.iter().filter(|notice|[286,287].contains(&notice.type_id)
        &&serde_json::from_str::<serde_json::Value>(&notice.data).is_ok_and(|data|data["itemID"]==item))
        .map(|notice|(notice.notification_id,notice.type_id,notice.created,notice.data.as_str())).collect();
    eprintln!("den actual durable attack/reinforcement notifications item={item} period={period}: {actual:?}");
    let (created,_)=first_notice.unwrap();
    assert_eq!(notices.iter().filter(|n|n.type_id==287&&n.created>=created&&n.created<created+period
        &&serde_json::from_str::<serde_json::Value>(&n.data).is_ok_and(|d|d["itemID"]==item)).count(),1,
        "all committed neighboring-hit notices share the native first cadence window");
    for kind in [286,287] {
        let notice=notices.iter().find(|r|r.type_id==kind&&serde_json::from_str::<serde_json::Value>(&r.data)
            .is_ok_and(|data|data["itemID"]==item)).expect("real reinforced and attacked personal notifications");
        let data:serde_json::Value=serde_json::from_str(&notice.data).unwrap();
        assert_eq!(data["aggressorCharacterID"],before.owner_id);
        if kind==286 {assert_eq!(data["timestampExited"],until);}
    }
    let condition=f.resources.world.with(system,move |s|s.combat_condition_snapshot(ship).unwrap().single().unwrap().clone()).await.unwrap();
    assert!(condition.now[0]>0.0,"real missile attacker remains alive");
    assert_eq!(mercenary_dens::get(&f.resources.db,item).await.unwrap().unwrap().reinforced_until,Some(until));
    assert!(!row.patrol_triggered,"the ordinary den has no authored response squad");
    assert!(f.resources.world.after(system,1100).await);
    let snapshot=flow::events::Snapshot::at(&row,filetime_now());
    scene.capture(f,capture,std::slice::from_ref(&snapshot),"paid-reinforcement").await;
    f.resources.world.unobserve_wait(item).await;
}

pub(super) async fn publish_definitions(f:&Fixture,capture:&mut capture::Capture,rx:&mut tokio::sync::mpsc::Receiver<bytes::Bytes>) {
    struct Restore {files:Vec<(std::path::PathBuf,Vec<u8>)>}
    impl Drop for Restore {fn drop(&mut self){for (path,bytes) in &self.files {std::fs::write(path,bytes).unwrap();}}}
    let root=std::path::PathBuf::from(std::env::var_os("INFINITY_DEN_SOURCE_DIR").expect("isolated authored Lua root"));
    assert_ne!(root.canonicalize().unwrap(),std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("lua").canonicalize().unwrap());
    let config=infinity_config::Config::load(std::mem::size_of::<crate::dao::mining_ledger::progress::ProgressLog>()).unwrap();
    assert_eq!(root.canonicalize().unwrap(),std::path::Path::new(&config.lua.scripts_dir).canonicalize().unwrap());
    let entry=root.join("mercenary_dens.lua");let data=root.join("content/mercenary_dens/data/policy.json");
    let old=service::production::current().unwrap();let next=format!("{}-consumer-publication",old.version);
    let restore=Restore {files:vec![(entry.clone(),std::fs::read(&entry).unwrap()),(data.clone(),std::fs::read(&data).unwrap())]};
    for (path,bytes) in &restore.files {
        let source=String::from_utf8(bytes.clone()).unwrap();assert!(source.contains(&old.version));
        std::fs::write(path,source.replace(&old.version,&next)).unwrap();
    }
    crate::lua::tests::daily_goals::reload().await;
    assert_eq!(service::production::current().unwrap().version,next);
    flow::events::notices(f,capture,rx,"definition-publication").await;
    drop(restore);
}
