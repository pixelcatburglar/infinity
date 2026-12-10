//! First-warp RPC acceptance over a real prepared pilot and actor flight.
//! The parent owns the database fixture and tears it down after this scenario.

use std::time::Duration;
use crate::{client::Client, services, space::{MODE_STOP, system::warp::WarpDestination}};
use infinity_service::call::Call;
use marshal::Value;

async fn has_ever_warped(client: &mut Client) -> bool {
    let kwargs = Value::None;
    let call = Call { request: None, service: "monolithTaskTrackerMgr", method: "HasEverWarped", args: &[], kwargs: &kwargs, bound: false, bind_params: None };
    match services::dispatch(client, &call).await.unwrap() {
        Value::Bool(value) => value,
        value => panic!("unexpected HasEverWarped result: {value:?}"),
    }
}

async fn drain(ctx: &super::super::Context) {
    crate::progress::drain(ctx.resources.db.clone(), ctx.resources.world.clone(), infinity_storage::jobs::Job {
        id: crate::progress::DRAIN_KIND.into(), kind: crate::progress::DRAIN_KIND.into(),
        due_at: infinity_core::time::filetime_now(), payload: "{}".into(),
    }).await.unwrap();
}

pub(super) async fn run(ctx: &super::super::Context, character: i64, ship: i64) {
    let world = &ctx.resources.world;
    let system = super::SYSTEM;
    let (mut client, _peer) = services::tests::client_with_sde(ctx.resources.db.clone(), character, ctx.resources.sde.clone()).await;
    assert!(!has_ever_warped(&mut client).await);
    assert!(!world.with(system, move |s| s.queue_warp(ship, 3000, WarpDestination::Exact([f64::NAN, 0.0, 0.0]), None)).await.unwrap());
    assert!(!has_ever_warped(&mut client).await);

    // A nearby request is only ordinary approach, never a warp flight.
    world.with(system, move |s| {
        let point = s.ball(ship).unwrap().pos;
        assert!(s.queue_warp(ship, 3000, WarpDestination::Exact(point), None));
    }).await.unwrap();
    assert!(world.after(system, 1000).await);
    world.flush_positions().await.unwrap();
    drain(ctx).await;
    assert!(!has_ever_warped(&mut client).await);

    // Queue and cancel in the same ordered action prefix, before activation.
    world.with(system, move |s| {
        let mut point = s.ball(ship).unwrap().pos;
        point[0] += 1_000_000.0;
        assert!(s.queue_warp(ship, 3000, WarpDestination::Exact(point), None));
        s.command(ship, |ball, _, _| { ball.stop(); Vec::new() });
    }).await.unwrap();
    assert!(!has_ever_warped(&mut client).await);
    assert!(world.after(system, 1000).await);
    assert_eq!(world.ball(system, ship).await.unwrap().mode, MODE_STOP);
    world.flush_positions().await.unwrap();
    drain(ctx).await;
    assert!(!has_ever_warped(&mut client).await);

    // An activated flight interrupted by an ordered Stop is not a completion.
    world.with(system, move |s| {
        let mut point = s.ball(ship).unwrap().pos;
        point[0] += 1_000_000.0;
        assert!(s.queue_warp(ship, 3000, WarpDestination::Exact(point), None));
    }).await.unwrap();
    tokio::time::timeout(Duration::from_secs(120), async {
        while !world.ball(system, ship).await.unwrap().is_warping() {
            assert!(world.after(system, 100).await);
        }
    }).await.expect("prepared pilot did not activate warp");
    world.with(system, move |s| s.command(ship, |ball, _, _| { ball.stop(); Vec::new() })).await.unwrap();
    assert!(world.after(system, 1000).await);
    assert_eq!(world.ball(system, ship).await.unwrap().mode, MODE_STOP);
    world.flush_positions().await.unwrap();
    drain(ctx).await;
    assert!(!has_ever_warped(&mut client).await);

    world.with(system, move |s| {
        let mut point = s.ball(ship).unwrap().pos;
        point[0] += 1_000_000.0;
        assert!(s.queue_warp(ship, 3000, WarpDestination::Exact(point), None));
    }).await.unwrap();
    assert!(!has_ever_warped(&mut client).await);
    let mut entered = false;
    tokio::time::timeout(Duration::from_secs(120), async {
        loop {
            let ball = world.ball(system, ship).await.unwrap();
            entered |= ball.is_warping();
            if entered && ball.mode == MODE_STOP { break; }
            assert!(world.after(system, 100).await);
        }
    }).await.expect("prepared pilot did not naturally complete warp");
    world.flush_positions().await.unwrap();
    // The existing progress consumer is asynchronous; the live observer alone
    // does not prove that the durable projection has been applied.
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            drain(ctx).await;
            if has_ever_warped(&mut client).await { break; }
            assert!(world.after(system, 100).await);
        }
    }).await.expect("durable warp completion was not projected");
    drop(client);
    let (mut relogged, _relog_peer) = services::tests::client_with_sde(ctx.resources.db.clone(), character, ctx.resources.sde.clone()).await;
    assert!(has_ever_warped(&mut relogged).await);
}
