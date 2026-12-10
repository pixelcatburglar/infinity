//! Real paid sovereignty endpoints shared by the reconnaissance acceptance scene.
//! Only the low-frequency campaign calendar uses a captured future timestamp.
mod diagnostics;
pub(super) mod placement;
mod relocation;

#[test]
#[ignore = "dedicated initialized SDE/content DB and unique fixture evidence path; one real paid renewal; run alone"]
fn paid_cycle_same_system_relocation_preserves_resident_fit() {
    super::super::run_scenario_options(|fixture|Box::pin(relocation::run(fixture)),Duration::from_secs(480),false,super::super::Scenario::Reconnaissance);
}
use super::super::{fixture::Fixture, native, node_navigation};
use crate::services::{combat::targeting_charges, sovereignty::{self, deploy::{self, DeployRequest}}};
use infinity_storage::dao::sovereignty::{capture, structures, systems};
use std::time::Duration;

pub(super) async fn durations(f:&Fixture)->[f64;3] {
    let effect=crate::services::effects::registry::resolve(&f.resources.sde,infinity_core::consts::dogma::EFFECT_ENTOSIS_LINK).unwrap();
    let attribute=effect.attribute(crate::services::effects::registry::EffectAttribute::Duration).unwrap();
    let mut durations=[0.0;3];
    for (pilot,duration) in durations.iter_mut().enumerate() {
        let fit=crate::services::fit::Fit::load(&f.resources.db,f.resources.sde.clone(),f.ids.characters[pilot],f.ids.ships[pilot]).await.unwrap();
        *duration=infinity_core::time::ms_to_seconds(fit.dogma.value(infinity_dogma::Key::Module(f.ids.modules[pilot]),attribute));
    }
    durations
}

pub(super) async fn near(f: &Fixture, pilot: usize, system: i64, target: i64) {
    // Command nodes may be persisted in a constellation system not yet loaded.
    f.resources.world.system(system).await.unwrap();
    let ship = f.ids.ships[pilot];
    let point = f.resources.world.with(system, move |actor| {
        let body = actor.sampled_ball(target).unwrap();
        let radius = actor.ball(ship).map_or(0.0, |b| f64::from(b.radius));
        [body.pos[0], body.pos[1], body.pos[2] + f64::from(body.radius) + radius + 100.0]
    }).await.unwrap();
    placement::place(f,pilot,system,point).await;
}

/// Wait for the actual worker to remove the endpoint or advance its claim epoch.
pub(super) async fn capture(f: &Fixture, pilot: usize, system: i64, target: i64, seconds: f64, warmup_rate: f64) {
    near(f,pilot,system,target).await;
    let (mut client, _peer) = native::client(f,pilot,system).await;
    // Observe real deliveries while forwarding them unchanged to this Client's
    // original inbox; no synthetic notifications or production getter is needed.
    let original_notifications=client.notify_tx.clone();
    let (notifications,mut received)=tokio::sync::mpsc::unbounded_channel();
    client.notify_tx=notifications;
    let mut remote=Vec::new();
    let mut remote_omitted=0;
    f.resources.world.register_pilot(f.ids.characters[pilot],client.notify_tx.clone());
    node_navigation::lock_target(f,pilot,system,target).await;
    let before = capture::read(&f.resources.db,target).await.unwrap().unwrap();
    let (point,stamp,slim) = f.resources.world.with(system, move |actor| (actor.sample_position(target).unwrap(),
        actor.current_time(),actor.ball(target).and_then(|ball|ball.slim.iter().find(|(key,_)|*key=="entosis_score").map(|(_,value)|value.clone())))).await.unwrap();
    eprintln!("recon paid stage-entry target={target} pilot={pilot} destiny_stamp={stamp} entosis_score={slim:?}");
    let duration = node_navigation::begin_paid_capture(f,pilot,system,target,&mut client,seconds,warmup_rate,
        [point[0] + 1.0e8,point[1],point[2]]).await;
    let slim = f.resources.world.with(system, move |actor| (actor.current_time(),
        actor.ball(target).and_then(|ball|ball.slim.iter().find(|(key,_)|*key=="entosis_score").map(|(_,value)|value.clone())))).await;
    eprintln!("recon paid after-warmup target={target} pilot={pilot} (destiny_stamp, entosis_score)={slim:?}");
    let activation=crate::services::combat::state().active.get(&f.ids.modules[pilot]).map(|active|active.stop.clone());
    let budget = Duration::from_secs_f64(seconds + infinity_core::time::ms_to_seconds(duration))
        .saturating_add(Duration::from_secs(120));
    eprintln!("recon paid stage target={target} pilot={pilot} capture_seconds={seconds} duration_ms={duration} post_warmup_timeout_s={}",budget.as_secs());
    let endpoint=tokio::time::timeout(budget,async {
        loop {
            diagnostics::received(&mut received,&original_notifications,&mut remote,&mut remote_omitted);
            let current = capture::read(&f.resources.db,target).await.unwrap();
            if current.as_ref().is_none_or(|row| row.ownership_epoch != before.ownership_epoch) { break; }
            if infinity_storage::dao::sovereignty::campaigns::for_hub(&f.resources.db,target).await.unwrap().is_some() { break; }
            assert!(f.resources.world.after(system,1000).await);
        }
    }).await;
    diagnostics::received(&mut received,&original_notifications,&mut remote,&mut remote_omitted);
    if endpoint.is_err() {
        eprintln!("recon timeout actual delivered OnRemoteMessage={remote:?}; omitted={remote_omitted}");
        diagnostics::snapshot(f,&mut client,pilot,system,target,activation).await;
        diagnostics::received(&mut received,&original_notifications,&mut remote,&mut remote_omitted);
        eprintln!("recon timeout actual delivered OnRemoteMessage after snapshot={remote:?}; omitted={remote_omitted}");
    }
    endpoint.expect("real paid endpoint worker deadline");
    targeting_charges::clear_locks_on(&f.resources.world,system,f.ids.ships[pilot],f.ids.characters[pilot]);
    tokio::time::timeout(Duration::from_secs(30),async {
        while crate::services::combat::state().active.contains_key(&f.ids.modules[pilot]) {
            assert!(f.resources.world.after(system,100).await);
        }
    }).await.expect("completed endpoint retires paid module");
    client.leave_world().await.unwrap();
}

pub(super) async fn deploy_claim(f: &Fixture, pilot: usize, source: i64) -> i64 {
    let hub = deploy::deploy(f.resources.clone(),f.identity(pilot),DeployRequest {
        source_item_id:source,quantity:1,whose_behalf:None,
    }).await.unwrap().item_id;
    let system = f.identity(pilot).system_id.unwrap();
    let seconds = capture::read(&f.resources.db,hub).await.unwrap().unwrap().capture_time_seconds;
    capture(f,pilot,system,hub,seconds,0.0).await;
    let claimed = systems::read(&f.resources.db,system).await.unwrap().unwrap();
    assert_eq!((claimed.hub_item_id,claimed.alliance_id),(Some(hub),Some(f.ids.alliances[usize::from(pilot==2)])));
    assert!(structures::read(&f.resources.db,hub).await.unwrap().is_some());
    hub
}

pub(super) async fn open_campaign(f: &Fixture, hub: i64) -> infinity_storage::dao::sovereignty::campaigns::CampaignRow {
    let r = &f.resources;
    let system = f.ids.systems[0];
    let owner = systems::read(&r.db,system).await.unwrap().unwrap();
    let now = infinity_core::time::filetime_now();
    let window = infinity_storage::dao::sovereignty::windows::read(&r.db,system,owner.ownership_epoch,now).await.unwrap()
        .into_iter().find(|row|row.state!=2 && row.starts_at<=now && now<row.ends_at)
        .expect("run within the real initial vulnerability window");
    eprintln!("recon actual production vulnerability window initial_world=true now={now} window={window:?}");
    let seconds = capture::read(&r.db,hub).await.unwrap().unwrap().capture_time_seconds * 2.0;
    capture(f,2,system,hub,seconds,0.0).await;
    let campaign = infinity_storage::dao::sovereignty::campaigns::for_hub(&r.db,hub).await.unwrap().unwrap();
    assert_eq!(campaign.adm,window.adm);
    assert_eq!(systems::read(&r.db,system).await.unwrap().unwrap(),owner);
    sovereignty::campaigns::advance(r,campaign.campaign_id,campaign.starts_at).await.unwrap();
    sovereignty::recovery::recover(r).await.unwrap();
    crate::space::sovereignty::open(&r.world);
    infinity_storage::dao::sovereignty::campaigns::read(&r.db,campaign.campaign_id).await.unwrap().unwrap()
}
