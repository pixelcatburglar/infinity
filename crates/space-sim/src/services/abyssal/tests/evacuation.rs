//! A killed seed and a distinct restart process exercise durable evacuation.
//! Parent, seed and restart retain their own runner-supplied receipts and argv.
use super::{fixture::{Scene,Pilot,approach},flow,assertions::{self,Assets},capture::{Capture,receipt}};
use infinity_storage::dao::abyssal::{self as dao,types::{RunState,MemberState}};
use serde::{Serialize,Deserialize};
use serde_json::{json,Value as Json};
use marshal::Value;
use std::{path::{Path,PathBuf},time::Duration,io::Write};

const EXACT:&str="services::abyssal::tests::shutdown_crash_evacuation_capture";

#[derive(Serialize,Deserialize)]
struct Survivor {
    account:i64,character:i64,ship:i64,key:i64,implant:i64,run:i64,mode:i64,
    origin:i64,items:Vec<i64>,assets:Assets,
}
#[derive(Serialize,Deserialize)]
struct Seed { process:u32,receipt:Json,argv:Vec<String>,active:Survivor,terminal:Survivor }

pub(super) async fn run() {
    match std::env::var("ABYSSAL_PROCESS_STAGE").as_deref() {
        Ok("seed")=>seed().await,
        Ok("restart")=>restart().await,
        Ok(other)=>panic!("unknown real process stage: {other}"),
        Err(_)=>parent().await,
    }
}

fn save_new(path:&Path,value:&impl Serialize) {
    let bytes=serde_json::to_vec_pretty(value).unwrap();
    let mut file=std::fs::OpenOptions::new().write(true).create_new(true).open(path).unwrap();
    file.write_all(&bytes).unwrap();file.sync_all().unwrap();
}
fn command(stage:&str,receipt:&Json,directory:&Path,manifest:&Path)->std::process::Command {
    let mut command=std::process::Command::new(std::env::current_exe().unwrap());
    command.args(["--exact",EXACT,"--ignored","--nocapture","--test-threads=1"]);
    command.env("ABYSSAL_PROCESS_STAGE",stage).env("ABYSSAL_CAPTURE_DIR",directory)
        .env("ABYSSAL_SEED_MANIFEST",manifest).env("ABYSSAL_RECEIPT",serde_json::to_string(receipt).unwrap())
        .env("ABYSSAL_RUN_ID",receipt["run"].as_str().unwrap());
    command
}

async fn parent() {
    let directory=PathBuf::from(std::env::var_os("ABYSSAL_CAPTURE_DIR").unwrap());
    let manifest=directory.join("crash-seed.json");
    let seed_receipt=receipt("ABYSSAL_SEED_RECEIPT");
    let restart_receipt=receipt("ABYSSAL_RESTART_RECEIPT");
    let parent_receipt=receipt("ABYSSAL_RECEIPT");
    assert_ne!(seed_receipt["run"],restart_receipt["run"]);
    assert_ne!(parent_receipt["run"],seed_receipt["run"]);
    assert_eq!(parent_receipt["run"].as_str(),Some(std::env::var("ABYSSAL_RUN_ID").unwrap().as_str()));
    assert_ne!(parent_receipt["run"],restart_receipt["run"]);
    let seed_dir=directory.join("seed-server-only");std::fs::create_dir(&seed_dir).unwrap();
    let restart_dir=directory.join("restart");std::fs::create_dir(&restart_dir).unwrap();
    let mut seed_command=command("seed",&seed_receipt,&seed_dir,&manifest);
    let seed_argv=std::iter::once(seed_command.get_program()).chain(seed_command.get_args()).map(|s|s.to_str().unwrap().to_owned()).collect::<Vec<_>>();
    let mut child=seed_command.spawn().unwrap();
    let readiness=tokio::time::timeout(Duration::from_secs(900),async {
        while !manifest.exists() {
            if let Some(status)=child.try_wait().unwrap(){panic!("seed exited before durable crash window: {status}");}
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }).await;
    if readiness.is_err(){child.kill().unwrap();let _=child.wait();panic!("seed failed to reach the real terminal/lease crash barrier");}
    let bytes=std::fs::read(&manifest).unwrap();
    let observed:Seed=serde_json::from_slice(&bytes).unwrap();
    assert_eq!(observed.process,child.id());
    assert_eq!(observed.receipt,seed_receipt);
    assert_eq!(observed.argv,seed_argv,"handoff contains the actual seed argv");
    child.kill().unwrap();
    let status=child.wait().unwrap();
    assert!(!status.success(),"seed must die without shutdown/drop cleanup");
    let mut restart_command=command("restart",&restart_receipt,&restart_dir,&manifest);
    let restart_argv=std::iter::once(restart_command.get_program()).chain(restart_command.get_args()).map(|s|s.to_str().unwrap().to_owned()).collect::<Vec<_>>();
    let mut restarted=restart_command.spawn().unwrap();
    save_new(&directory.join("process-evidence.json"),&json!({"classification":"server-only/not-native-captured","parent_receipt":parent_receipt,
        "parent_process":std::process::id(),"parent_argv":std::env::args().collect::<Vec<_>>(),"seed_receipt":seed_receipt,
        "seed_process":child.id(),"seed_argv":seed_argv,"seed_exit":status.to_string(),"seed_killed":true,
        "manifest_sha256":infinity_core::hash::sha256_hex(&bytes),"restart_receipt":restart_receipt,
        "restart_process":restarted.id(),"restart_argv":restart_argv}));
    let status=restarted.wait().unwrap();
    save_new(&directory.join("restart-exit.json"),&json!({"receipt":restart_receipt,"exit":status.to_string(),"success":status.success()}));
    assert!(status.success(),"distinct restarted process must prove both recovery modes");
}

async fn snapshot(scene:&Scene,pilot:&Pilot)->Survivor {
    Survivor {account:pilot.owner.account,character:pilot.owner.character,ship:pilot.owner.ship,key:pilot.key,implant:pilot.implant,
        run:pilot.run.unwrap(),mode:pilot.mode,origin:scene.origin,items:pilot.owner.items.clone(),assets:Assets::read(&scene.db,pilot.owner.character).await}
}

async fn seed() {
    Box::pin(async move {
    let scene=Scene::new().await;
    let mut capture=Capture::new("evacuation");
    let mut terminal=scene.pilot(1,true).await;
    flow::deploy(&scene,&mut capture,&mut terminal,"seed-terminal",vec![]).await;
    super::fixture::sustain::start(&mut terminal.client,terminal.mode).await;
    flow::clear(&scene,&mut terminal,1).await;
    let gate=flow::gate(&scene,&terminal,1).await;
    approach(&mut terminal.client,gate).await;
    flow::call(&mut capture,&mut terminal,"seed-terminal-second-room".into(),"AbyssalGateActivation",vec![Value::Int(gate)],vec![],Value::None,false).await;
    let mut active=scene.pilot(1,false).await;
    flow::deploy(&scene,&mut capture,&mut active,"seed-active",vec![]).await;
    capture.finish();
    scene.world.flush_positions().await.unwrap();
    let terminal_run=terminal.run.unwrap();
    let first=dao::rooms::list(&scene.db,terminal_run).await.unwrap().into_iter().find(|r|r.room==1).unwrap();
    // The player is in room two. Holding the existing empty-room snapshot gate
    // cannot block that player's evacuation transaction, only terminal cleanup.
    let _cleanup_gate=scene.world.lock_condition_snapshot(first.system_id).await.unwrap();
    let db=scene.db.clone();let world=scene.world.clone();
    let shutdown=tokio::spawn(async move{super::super::evacuation::shutdown(&db,&world).await});
    tokio::time::timeout(Duration::from_secs(60),async {
        loop {
            let run=dao::runs::get(&scene.db,terminal_run).await.unwrap().unwrap();
            if run.state==RunState::Evacuated {break}
            assert!(!shutdown.is_finished(),"cleanup must still be held by its real snapshot gate");
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }).await.unwrap();
    assert_eq!(dao::leases::list(&scene.db,terminal_run).await.unwrap().len(),3);
    assert_eq!(dao::members::get(&scene.db,terminal_run,terminal.owner.character).await.unwrap().unwrap().state,MemberState::Evacuated);
    assert_eq!(dao::members::get(&scene.db,active.run.unwrap(),active.owner.character).await.unwrap().unwrap().state,MemberState::Inside);
    let active_first=dao::rooms::list(&scene.db,active.run.unwrap()).await.unwrap().into_iter().find(|r|r.room==1).unwrap();
    let _active_gate=scene.world.lock_condition_snapshot(active_first.system_id).await.unwrap();
    let evidence=Seed {process:std::process::id(),receipt:receipt("ABYSSAL_RECEIPT"),argv:std::env::args().collect(),
        active:snapshot(&scene,&active).await,terminal:snapshot(&scene,&terminal).await};
    let manifest=PathBuf::from(std::env::var_os("ABYSSAL_SEED_MANIFEST").unwrap());
    // Publish only a fully fsynced handoff. The parent kills this process, not
    // merely its World, while the real terminal cleanup remains blocked.
    let staged=manifest.with_extension("writing");save_new(&staged,&evidence);std::fs::rename(staged,manifest).unwrap();
    loop {tokio::time::sleep(Duration::from_secs(60)).await;}
    }).await
}

async fn restored(scene:&Scene,saved:Survivor)->Pilot {
    let (mut client,peer)=crate::services::tests::client_with_sde(scene.db.clone(),saved.character,scene.sde.clone()).await;
    client.world=scene.world.clone();client.login.user_id=saved.account;
    client.session.apply(vec![("userid",Value::Int(saved.account)),("charid",Value::Int(saved.character)),("shipid",Value::Int(saved.ship)),
        ("corpid",Value::Int(1)),("solarsystemid",Value::Int(saved.origin)),("solarsystemid2",Value::Int(saved.origin)),("stationid",Value::None)]);
    Pilot {client,owner:crate::services::tests::fixture::ShipFixture {account:saved.account,character:saved.character,ship:saved.ship,items:saved.items},
        loadout:None,key:saved.key,implant:saved.implant,cargo_fill:None,mode:saved.mode,run:Some(saved.run),_peer:peer}
}

async fn restart() {
    Box::pin(async move {
    let seed:Seed=serde_json::from_slice(&std::fs::read(std::env::var_os("ABYSSAL_SEED_MANIFEST").unwrap()).unwrap()).unwrap();
    assert_ne!(seed.process,std::process::id(),"a genuinely different OS process");
    assert_eq!(receipt("ABYSSAL_RECEIPT"),receipt("ABYSSAL_RESTART_RECEIPT"));
    let scene=Scene::new().await;
    assert!(dao::runs::get(&scene.db,seed.active.run).await.unwrap().unwrap().state==RunState::Running);
    assert_eq!(dao::runs::get(&scene.db,seed.terminal.run).await.unwrap().unwrap().state,RunState::Evacuated);
    assert_eq!(dao::leases::list(&scene.db,seed.terminal.run).await.unwrap().len(),3);
    let terminal_before=dao::members::get(&scene.db,seed.terminal.run,seed.terminal.character).await.unwrap().unwrap();
    let terminal_run_before=dao::runs::get(&scene.db,seed.terminal.run).await.unwrap().unwrap();
    let terminal_objects=dao::objects::list(&scene.db,seed.terminal.run).await.unwrap();
    let terminal_assets=Assets::read(&scene.db,seed.terminal.character).await;
    assert_eq!(terminal_assets,seed.terminal.assets,"seed's terminal durable inventory survives the killed process unchanged");
    let active_expected=seed.active.assets.clone().at_origin(seed.active.ship,seed.active.origin);
    super::super::evacuation::startup(&scene.db,&scene.world).await.unwrap();
    for saved in [&seed.active,&seed.terminal] {assertions::terminal(&scene.db,saved.run,RunState::Evacuated).await;}
    assert_eq!(dao::members::get(&scene.db,seed.terminal.run,seed.terminal.character).await.unwrap(),Some(terminal_before.clone()),"terminal cleanup never returns or settles a member again");
    let terminal_run_after=dao::runs::get(&scene.db,seed.terminal.run).await.unwrap().unwrap();
    assert_eq!((terminal_run_after.revision,terminal_run_after.finished_at),(terminal_run_before.revision,terminal_run_before.finished_at),
        "cleanup does not finish an already terminal run again");
    assert_eq!(dao::objects::list(&scene.db,seed.terminal.run).await.unwrap(),terminal_objects,
        "cleanup cannot regenerate object identities, deaths or loot claims");
    assert_eq!(Assets::read(&scene.db,seed.terminal.character).await,terminal_assets,"terminal cleanup preserves returned property");
    assert_eq!(Assets::read(&scene.db,seed.active.character).await,active_expected,"restart preserves persisted HP/heat/ammo/items, changes only hull origin");
    for saved in [&seed.active,&seed.terminal] {
        for room in dao::rooms::list(&scene.db,saved.run).await.unwrap() {
            assert!(!scene.world.running_handles().iter().any(|(id,_)|*id==room.system_id),"startup must never cold-restart NPC actors");
        }
    }
    let active_member=dao::members::get(&scene.db,seed.active.run,seed.active.character).await.unwrap().unwrap();
    super::super::evacuation::startup(&scene.db,&scene.world).await.unwrap();
    assert_eq!(Assets::read(&scene.db,seed.active.character).await,active_expected,"repeat startup is asset-idempotent");
    assert_eq!(Assets::read(&scene.db,seed.terminal.character).await,terminal_assets,"repeat startup preserves terminal property");
    assert_eq!(dao::members::get(&scene.db,seed.active.run,seed.active.character).await.unwrap(),Some(active_member),
        "repeat startup cannot return the live survivor twice");
    for saved in [&seed.active,&seed.terminal] {assertions::terminal(&scene.db,saved.run,RunState::Evacuated).await;}
    assert_eq!(dao::members::get(&scene.db,seed.terminal.run,seed.terminal.character).await.unwrap(),Some(terminal_before));
    let mut active=restored(&scene,seed.active).await;
    let terminal=restored(&scene,seed.terminal).await;
    let mut capture=Capture::new("evacuation");
    flow::ready(&mut capture,&mut active,"crash-recovery-assets-and-terminal-leases-verified",vec!["crash-restart","no-duplicate-assets","leases-reclaimed"]).await;
    let mut normal=scene.pilot(1,false).await;
    flow::deploy(&scene,&mut capture,&mut normal,"normal-shutdown",vec![]).await;
    let run=normal.run.unwrap();
    let before=Assets::read(&scene.db,normal.owner.character).await;
    super::super::evacuation::shutdown(&scene.db,&scene.world).await.unwrap();
    assertions::terminal(&scene.db,run,RunState::Evacuated).await;
    let after=Assets::read(&scene.db,normal.owner.character).await;
    assert_eq!(after.rows,before.clone().at_origin(normal.owner.ship,scene.origin).rows,"normal drain preserves inventory identity and quantities");
    assert_eq!(after.wallets,before.wallets,"normal drain does not settle money");
    assert_eq!(after.charges,before.charges,"normal drain does not refill ammunition");
    let settled=dao::members::get(&scene.db,run,normal.owner.character).await.unwrap().unwrap();
    super::super::evacuation::shutdown(&scene.db,&scene.world).await.unwrap();
    assert_eq!(dao::members::get(&scene.db,run,normal.owner.character).await.unwrap(),Some(settled));
    assert_eq!(Assets::read(&scene.db,normal.owner.character).await,after,"repeat shutdown changes no settled assets or conditions");
    normal.client.session.apply(vec![("solarsystemid",Value::Int(scene.origin)),("solarsystemid2",Value::Int(scene.origin))]);
    flow::ready(&mut capture,&mut normal,"normal-shutdown-conservation-verified",vec!["normal-shutdown"]).await;
    capture.finish();
    scene.cleanup(vec![active,terminal,normal]).await;
    }).await
}
