//! Real extraction-reservation boundaries on the shared player-flow scene.
//! Exercises actual scene exit and warp entry, not a synthetic reservation map.
use crate::{services::{skyhooks::model::Resources,ship::{self,WarpCommit}},space::system::warp::WarpDestination};
use infinity_service::identity::Identity;
use crate::space::system::navigation::{NavigationCommand,NavAdmission};

async fn applied_prefix(resources:&Resources,system:i64) {
    let (tx,rx)=tokio::sync::oneshot::channel();
    resources.world.with(system,move |s|s.queue_destiny_flush(tx)).await.unwrap();
    rx.await.expect("actual destiny action prefix must finish");
}

fn diagnostic(s:&crate::space::System,ship:i64,stage:&str) {
    let ball=s.ball(ship).unwrap();
    eprintln!("skyhook navigation {stage}: held={} phase={:?} mode_locked={} immobile_until={:?} now={} recloner={} mode={} goto={:?} throttle={}",
        s.structure_access_held(ship),s.combat_phase(ship),crate::services::effects::active_cycle::mode_locked(s,ship),
        s.super_weapon_immobile_until(ship),s.now_ms(),s.recloning_protected(ship,infinity_core::time::filetime_now()),
        ball.mode,ball.goto,ball.speed_fraction);
}

/// The caller owns the real reservation throughout this helper. A refused
/// navigation action retains its ordinary wire None; it is not an RPC error.
pub(crate) async fn navigation_prohibited(resources:&Resources,identity:&Identity)->NavigationCommand {
    let system=identity.system_id.unwrap();let ship=identity.ship_id.unwrap();
    let (before,command)=resources.world.with(system,move |s| {
        assert!(s.structure_access_held(ship));
        diagnostic(s,ship,"held before request");
        let ball=s.ball(ship).unwrap();
        // Point opposite the current destination's Y heading. Even a moving
        // ship cannot already have the selected intent.
        let y=if ball.goto[1]>ball.pos[1] {-1.0}else{1.0};
        ((ball.mode,ball.goto,ball.follow_id,ball.follow_range,ball.speed_fraction),
            NavigationCommand::Direction([0.0,y,0.0]))
    }).await.unwrap();
    let reply=ship::movement(identity,&resources.world,Some(system),command).await.unwrap();
    assert_eq!(reply,marshal::Value::None);
    applied_prefix(resources,system).await;
    resources.world.with(system,move |s| {
        assert!(s.structure_access_held(ship),"refused movement must not release the extraction reservation");
        diagnostic(s,ship,"held after actual prefix");
        let ball=s.ball(ship).unwrap();
        assert_eq!((ball.mode,ball.goto,ball.follow_id,ball.follow_range,ball.speed_fraction),before,
            "the refused navigation intent must never be applied; position and velocity may naturally coast");
        assert!(matches!(s.navigation_admission(ship,command),NavAdmission::Unchanged));
    }).await.unwrap();
    command
}

/// The caller has dropped its reservation. Mailbox/timer completion alone is
/// not action completion: steering applies at the next destiny boundary.
pub(crate) async fn navigation_released(resources:&Resources,identity:&Identity,command:NavigationCommand) {
    let system=identity.system_id.unwrap();let ship=identity.ship_id.unwrap();
    let before=resources.world.with(system,move |s| {
        diagnostic(s,ship,"released before request");
        assert!(!s.structure_access_held(ship),"the owning RAII reservation must actually release");
        assert!(!s.recloning_protected(ship,infinity_core::time::filetime_now()),"this movement scene has no pending arrival consume");
        assert!(matches!(s.navigation_admission(ship,command),NavAdmission::Ordinary),"released fixture must enter actual Ordinary navigation");
        let ball=s.ball(ship).unwrap();
        (ball.mode,ball.goto,ball.follow_id,ball.follow_range,ball.speed_fraction)
    }).await.unwrap();
    assert_eq!(ship::movement(identity,&resources.world,Some(system),command).await.unwrap(),marshal::Value::None);
    applied_prefix(resources,system).await;
    resources.world.with(system,move |s| {
        diagnostic(s,ship,"released after actual prefix");
        let ball=s.ball(ship).unwrap();
        assert_ne!((ball.mode,ball.goto,ball.follow_id,ball.follow_range,ball.speed_fraction),before,
            "the same chosen Direction must really change navigation after reservation release");
    }).await.unwrap();
}

pub(crate) async fn boundaries(resources:&Resources,identity:&Identity,parent:i64) {
    let system=identity.system_id.unwrap();let ship=identity.ship_id.unwrap();
    let held=resources.world.reserve_structure_access(system,crate::space::access::Target::Skyhook(parent),identity.char_id,ship,infinity_core::consts::DRONE_SCOOP_RANGE).await.unwrap();
    let _command=navigation_prohibited(resources,identity).await;
    resources.world.with(system,move |s| {
        assert!(s.remove_ball(ship).is_none(),"scene exit must not cross the extraction reservation");
        assert!(s.contains(ship));
        let revision=s.projection_revision(ship);
        let submitted=ship::commit_warp(s,ship,revision,false,1,WarpDestination::Exact([1.0;3]),None);
        assert!(matches!(submitted.admission,WarpCommit::Immobile),"actual warp admission must respect the same reservation");
        assert!(s.contains(ship));
    }).await.unwrap();
    drop(held);
    resources.world.with(system,move |s|assert!(!s.structure_access_held(ship))).await.unwrap();
}
