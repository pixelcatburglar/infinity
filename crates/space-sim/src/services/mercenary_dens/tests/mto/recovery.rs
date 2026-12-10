//! Paid same-wave death followed by a genuinely fresh-process continuation.
//! The child restores the same UUID, rooms, waves, surviving NPCs and wrecks;
//! it finishes the complete remaining graph through paid combat, then settles
//! and loots exactly once. No other template is fought in this exact.
use super::{Fixture, initial, navigation, combat, events::Events};
use super::super::{session, mto_capture::Capture};
use crate::services::tests::fixture::combat as weapons;
use infinity_storage::dao::{dungeon_instances as instances, mercenary_den_activities as activities,
    mercenary_dens as dens, items};
use serde::{Serialize, Deserialize};
use std::sync::{Arc,Mutex};

const ENV: &str = "INFINITY_MTO_COLD_SNAPSHOT";
const CHILD: &str = "services::sovereignty::tests::integration::mercenary_den_economy::mto::mto_cold_recovery_child";
#[derive(Serialize, Deserialize)]
struct Saved {
    ids: super::super::Ids,
    pending: String,
    fittings: Vec<(Vec<(i64,i32)>,Vec<(i64,i32)>)>,
    den: i64, owner: i64, levels: [i64;3],
    activities: Vec<(String,String,Option<i64>,[i64;3])>,
    instances: Vec<(String,i64,Option<String>,Vec<i64>)>,
    members: Vec<(i64,i64,String,i32,bool,[f64;3],[f64;3])>,
    waves: Vec<(i64,String,bool,bool)>,
    wrecks: Vec<(i64,i64)>,
    loot: Vec<(i64,i64,i64,i32,i64)>,
}

pub(super) async fn run(f: &Fixture) {
    let began=std::time::Instant::now();
    let scene=initial::prepare(f,&[2],(0,100,0),3600,0,&[]).await;
    assert_eq!(scene.offers[0].template_id,12368);
    f.admit_mto(scene.den.system_id).await;
    let (mut c,_peer,mut traffic)=session::connect(f,0).await;
    let (mut other,_other_peer,_other_traffic)=session::connect(f,1).await;
    let fit=super::loadout::current(f,0).await;
    let other_fit=super::loadout::current(f,1).await;
    let mut capture=Capture::new("recovery12368");
    let mut events=Events::default();
    let mut stream=crate::gateway::tests::notice_stream(&f.resources.world,[9;16],f.ids.characters[0],4096);
    let pending=initial::start(f,&c,&scene.offers[0],&mut capture,&mut events).await;
    navigation::expect(f,&pending,&mut events).await;
    navigation::enter_pair(f,&mut c,&mut other,&pending,&mut capture,"intermediate-template").await;
    eprintln!("MTO phase=recovery12368 step=real-combat-room elapsed={:?}",began.elapsed());
    let plan = instances::members(&f.resources.db,pending.site_id).await.unwrap();
    let pin = crate::lua::retained_content("mercenary_activities",&pending.content_version).unwrap();
    let definition = &pin.mercenary_activities().unwrap().dungeons.sites[&pending.template_id];
    let first = plan.iter().find(|member|member.wave_key==definition.waves[0].key).unwrap();
    combat::kill_one(f,&mut other,&other_fit,&pending,first.npc_id).await;
    let survivors = instances::members(&f.resources.db,pending.site_id).await.unwrap();
    assert!(survivors.iter().any(|member|member.wave_key==first.wave_key&&member.dead));
    assert!(survivors.iter().any(|member|member.wave_key==first.wave_key&&!member.dead),
        "cold recovery begins after a real paid death while the same production wave remains active");
    events.drain(&mut capture, &mut stream.rx, &mut traffic);
    c.leave_world().await.unwrap(); other.leave_world().await.unwrap();
    f.resources.world.quiesce_loaded().await;
    f.resources.world.flush_positions().await.unwrap();
    let den = dens::get(&f.resources.db, scene.den.item_id).await.unwrap().unwrap();
    assert_eq!((den.development,den.anarchy,den.infomorphs),(0,100,0));
    let mut saved = Saved {ids:f.ids,pending:pending.activity_id.clone(),
        fittings:vec![(fit.weapons.clone(),fit.support.clone()),(other_fit.weapons.clone(),other_fit.support.clone())],
        den:den.item_id,owner:den.owner_id,levels:[den.development,den.anarchy,den.infomorphs],
        activities:Vec::new(),instances:Vec::new(),members:Vec::new(),waves:Vec::new(),wrecks:Vec::new(),loot:Vec::new()};
    for original in std::slice::from_ref(&pending) {
        let instance = instances::get(&f.resources.db,&original.activity_id).await.unwrap().unwrap();
        let activity = activities::get(&f.resources.db,&original.activity_id).await.unwrap().unwrap();
        saved.activities.push((activity.id,activity.status,activity.completed_at,
            [activity.development_delta,activity.anarchy_delta,activity.infomorph_delta]));
        saved.instances.push((instance.activity_id,instance.site_id,instance.terminal,instance.active_rooms));
        for member in instances::members(&f.resources.db,instance.site_id).await.unwrap() {
            saved.members.push((member.npc_id,member.site_id,member.wave_key,member.type_id,member.dead,member.pos,member.health));
            if let Some(wreck)=items::persistent_debris::by_source(&f.resources.db,member.npc_id).await.unwrap() {
                saved.wrecks.push((member.npc_id,wreck.root));
                for item in items::loading::load_items(&f.resources.db,items::loading::ItemQuery::Location(wreck.root)).await.unwrap() {
                    saved.loot.push((item.item_id,item.owner_id,item.location_id,item.type_id,item.quantity));
                }
            }
        }
        for wave in instances::waves(&f.resources.db,instance.site_id).await.unwrap() {
            saved.waves.push((instance.site_id,wave.key,wave.started,wave.cleared));
        }
    }
    assert!(!saved.wrecks.is_empty(),"the paid same-wave kill must retain its real durable wreck");
    assert!(events.seen.contains("eve_public.sovereignty.mercenaryden.activity.api.StartedNotice"));
    eprintln!("MTO phase=recovery12368 step=committed-cold-snapshot elapsed={:?}",began.elapsed());
    capture.save();
    let executable = std::env::current_exe().unwrap();
    let mut source:serde_json::Value=serde_json::from_str(&std::env::var("INFINITY_MTO_CAPTURE_SOURCE").unwrap()).unwrap();
    source["producer_command"]=serde_json::json!([executable.to_string_lossy(),"--exact",CHILD,"--ignored","--test-threads=1","--nocapture"]);
    let output=std::path::PathBuf::from(std::env::var_os("INFINITY_MTO_CAPTURE_OUTPUT").unwrap()).with_extension("child.json");
    let status=std::process::Command::new(executable)
        .args(["--exact",CHILD,"--ignored","--test-threads=1","--nocapture"])
        .env(ENV,serde_json::to_string(&saved).unwrap())
        .env("INFINITY_MTO_CAPTURE_OUTPUT",output)
        .env("INFINITY_MTO_CAPTURE_RUN",format!("{}/child",std::env::var("INFINITY_MTO_CAPTURE_RUN").unwrap()))
        .env("INFINITY_MTO_CAPTURE_SOURCE",serde_json::to_string(&source).unwrap()).status().unwrap();
    assert!(status.success(),"fresh-process continuation must finish the remaining original graph without resurrection or replay rewards");
}

pub(super) async fn child() {
    let saved:Saved=serde_json::from_str(&std::env::var(ENV).expect("parent-owned committed snapshot")).unwrap();
    crate::tests::init_config();
    let recorded=Arc::new(Mutex::new(super::super::super::fixture::Recorded::default()));
    let f=Fixture::resume(saved.ids,recorded).await;
    let db=&f.resources.db;let world=&f.resources.world;
    let den=dens::get(db,saved.den).await.unwrap().unwrap();
    assert_eq!([den.development,den.anarchy,den.infomorphs],saved.levels);
    assert_eq!(den.owner_id,saved.owner);
    for (id,status,completed,deltas) in &saved.activities {
        let row=activities::get(db,id).await.unwrap().unwrap();
        assert_eq!((&row.status,row.completed_at,[row.development_delta,row.anarchy_delta,row.infomorph_delta]),(status,*completed,*deltas));
    }
    for (id,site,terminal,rooms) in &saved.instances {
        let row=instances::get(db,id).await.unwrap().unwrap();
        assert_eq!((&row.activity_id,row.site_id,&row.terminal,&row.active_rooms),(id,*site,terminal,rooms));
        let current=instances::members(db,*site).await.unwrap();
        for expected in saved.members.iter().filter(|member|member.1==*site) {
            let actual=current.iter().find(|member|member.npc_id==expected.0).unwrap();
            assert_eq!((actual.type_id,actual.dead,&actual.wave_key,actual.pos,actual.health),
                (expected.3,expected.4,&expected.2,expected.5,expected.6));
            let npc=actual.npc_id;let system=row.system_id;
            if actual.dead {assert!(world.with(system,move |actor|!actor.contains(npc)).await.unwrap(),"committed dead identities cannot resurrect");}
            else if saved.waves.iter().any(|wave|wave.0==*site&&wave.1==actual.wave_key&&wave.2&&!wave.3) {
                let health=expected.6;
                let restored=world.with(system,move |actor| {
                    let condition=actor.combat_condition_snapshot(npc)?.single()?.clone();
                    Some(std::array::from_fn::<_,3,_>(|layer|if condition.stats.max[layer]>0.0 {condition.now[layer]/condition.stats.max[layer]}else{health[layer]}))
                }).await.flatten().expect("the surviving same-wave NPC is restored, not a fresh replacement");
                assert!(restored.iter().zip(health).all(|(actual,expected)|(*actual-expected).abs()<1e-6));
            }
        }
        for (_,key,started,cleared) in saved.waves.iter().filter(|wave|wave.0==*site) {
            let states=instances::waves(db,*site).await.unwrap();
            let actual=states.iter().find(|wave|wave.key==*key).unwrap();
            assert_eq!((actual.started,actual.cleared),(*started,*cleared));
        }
    }
    for (source,root) in &saved.wrecks {
        let wreck=items::persistent_debris::by_source(db,*source).await.unwrap().unwrap();
        assert_eq!(wreck.root,*root,"cold recovery preserves the actual paid-kill wreck identity");
    }
    for (id,owner,location,type_id,quantity) in &saved.loot {
        let item=items::loading::load_items(db,items::loading::ItemQuery::Id(*id)).await.unwrap().pop().unwrap();
        assert_eq!((item.owner_id,item.location_id,item.type_id,item.quantity),(*owner,*location,*type_id,*quantity));
    }
    let (mut c,_peer,mut traffic)=session::connect(&f,0).await;
    let (mut other,_other_peer,_other_traffic)=session::connect(&f,1).await;
    let fit=weapons::Loadout{weapons:saved.fittings[0].0.clone(),support:saved.fittings[0].1.clone()};
    let other_fit=weapons::Loadout{weapons:saved.fittings[1].0.clone(),support:saved.fittings[1].1.clone()};
    let pending=instances::get(db,&saved.pending).await.unwrap().unwrap();
    let offer=activities::get(db,&saved.pending).await.unwrap().unwrap();
    let mut capture=Capture::new("recovery-child12368");
    let mut events=Events::default();
    navigation::expect(&f,&pending,&mut events).await;
    events.terminal(&offer,[10,-20,0]);
    let mut stream=crate::gateway::tests::notice_stream(world,[9;16],saved.owner,4096);
    combat::clear(&f,&mut c,&fit,&pending,Some((&mut other,&other_fit))).await;
    combat::assert_result(&f,&offer,[10,-20,0]).await;
    combat::take_boss_loot(&f,&mut c,&pending).await;
    tokio::join!(
        navigation::exit(&f,&mut c,&pending),
        navigation::exit(&f,&mut other,&pending));
    events.drain(&mut capture,&mut stream.rx,&mut traffic);
    let terminal=dens::get(db,saved.den).await.unwrap().unwrap();
    assert_eq!([terminal.development,terminal.anarchy,terminal.infomorphs],[10,80,0]);
    capture.save();
    c.leave_world().await.unwrap();other.leave_world().await.unwrap();
    world.quiesce_loaded().await;
}
