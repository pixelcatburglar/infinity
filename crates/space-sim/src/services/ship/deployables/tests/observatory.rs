//! Real Observatory cargo Drop, no-retrieval refusal and attributed destruction.
//! Captures root-dispatch calls and the complete real actor uncloak batch against
//! an independent pre-action oracle. Native execution remains a separate check;
//! deterministic Observatory probability and protection scenarios live beside the actor.
use super::*;
use crate::services::tests::journal::{Capture, HIC_DEPLOYABLES, plan_call, scalar};
use infinity_sde::space_components::remaining::Behaviour;
use serde_json::{json, Value as Json};

const EXACT: &str = "services::ship::deployables::tests::observatory::native_observatory_drop_refuses_scoop_and_destruction_retires_root";

/// Independent client event contract, not built with the producer's constructors.
fn decloak_oracle(ship: i64, lo: i64, hi: i64, collisions: bool) -> Json {
    let sequence = |kind: &str, items: Vec<Json>| json!({"type":kind,"items":items});
    let event = |name: &str, args: Vec<Json>| sequence("tuple", vec![
        json!({"type":"long","min":lo,"max":hi}),
        sequence("tuple", vec![scalar("str", json!(name)), sequence("tuple", args)]),
    ]);
    let none = || json!({"type":"none"});
    let mut events = vec![event("UncloakBall", vec![scalar("long", json!(ship))])];
    if !collisions {
        events.push(event("SetBallMassive", vec![scalar("long", json!(ship)), scalar("bool", json!(false))]));
    }
    events.push(event("OnSpecialFX", vec![
        scalar("long", json!(ship)), none(), none(), none(), none(),
        scalar("str", json!("effects.Uncloak")), scalar("bool", json!(false)),
        scalar("int", json!(1)), scalar("int", json!(0)), scalar("int", json!(-1)),
        scalar("int", json!(0)), none(), scalar("int", json!(0)), none(),
    ]));
    sequence("tuple", vec![sequence("list", events), scalar("bool", json!(false))])
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with real SDE; run this exact test in its own process"]
async fn native_observatory_drop_refuses_scoop_and_destruction_retires_root() {
    start_content_host().await;
    owned_case(|mut f, _, mobile| async move {
        crate::services::tests::fixture::park_clear_for_depot(&f.world, &f.sde, f.system, f.ship).await;
        let definition = f.sde.types.iter().find_map(|ty| {
            let definition = f.sde.space_components.remaining(ty.type_id)?;
            (matches!(definition.behaviour, Behaviour::Observatory { .. }) && !definition.suspect_when_deployed)
                .then_some((ty.type_id, definition.clone()))
        }).expect("published non-suspect Observatory");
        let (type_id, profile) = definition;
        let source = super::cyno::stock(&f, type_id).await;
        // A singleton source makes the independent pre-action ID oracle exact.
        f.db.execute("UPDATE game.items SET quantity=1,singleton=true WHERE item_id=$1", &[&source]).await.unwrap();
        let bind = Value::tuple([Value::Int(f.system), Value::Int(i64::from(GROUP_SOLAR_SYSTEM))]);
        let args = [Value::list([Value::tuple([Value::Int(source), Value::Int(1)])]), Value::None, Value::Int(0)];
        let mut expected = Vec::new();
        plan_call(&mut expected, "drop", f.owner, "ship", "Drop", json!([[[source,1]],null,0]),
            json!({"type":"dict","items":[[scalar("int",json!(source)),{"type":"list","items":[scalar("int",json!(source))]}]]}));
        plan_call(&mut expected, "no-scoop", f.owner, "ship", "Scoop", json!([source]),
            json!({"type":"error","message":infinity_core::messages::MSG_CUSTOM_NOTIFY,
                "params":{"type":"dict","items":[[scalar("text",json!("notify")),scalar("text",json!(infinity_core::messages::ITEM_NOT_AT_ORIGINAL_LOCATION))]]}}));
        for record in &mut expected { record["bind_params"] = json!([f.system,GROUP_SOLAR_SYSTEM]); }
        let stamp = f.world.with(f.system, |s| s.current_time()).await.unwrap();
        expected.push(json!({"id":"decloak","kind":"notification","stream":f.owner.to_string(),
            "service":"DoDestinyUpdate","expected":decloak_oracle(f.ship,stamp,stamp+60,infinity_config::game().space.collisions)}));
        let mut capture = Capture::freeze(HIC_DEPLOYABLES, "observatory", EXACT, expected);
        let reply = capture.call(&mut f.client, "drop", "ship", "Drop", &args, Some(&bind)).await.unwrap();
        assert_eq!(reply, Value::Dict(vec![(Value::Int(source), Value::list([Value::Int(source)]))]));
        let deployed = state(&f.db, source).await;
        mobile.send((source, Some((deployed.deployment_id, 0)))).unwrap();
        assert_eq!(deployed.kind, super::super::KIND_OBSERVATORY);
        assert_eq!(deployed.phase, super::super::PHASE_DEPLOYING);
        assert_eq!(deployed.phase_ready_at - deployed.deployed_at,
            infinity_core::time::filetime_ticks_from_seconds(profile.deploy.activate_seconds));
        let before = row(&f.db, source).await;
        assert!(capture.call(&mut f.client, "no-scoop", "ship", "Scoop", &[Value::Int(source)], Some(&bind)).await.is_err());
        assert_eq!(row(&f.db, source).await, before);

        let ship = f.ship;
        // Clear the deployed object's proximity-decloak sphere before cloaking.
        f.world.with(f.system, move |s| {
            let unit = s.ball(source).unwrap();
            let gap = 10_000.0 + f64::from(unit.radius) + f64::from(s.ball(ship).unwrap().radius);
            let position = crate::space::add(unit.pos, [gap, 0.0, 0.0]);
            s.command(ship, move |ball, _, _| { ball.pos = position; Vec::new() });
        }).await.unwrap();
        assert!(f.world.after(f.system, 1100).await);
        let (tx, mut scene) = tokio::sync::mpsc::unbounded_channel();
        f.world.observe(f.system, f.owner, ship, tx).await.unwrap();
        while scene.try_recv().is_ok() {}
        let cloak = Arc::new(AtomicBool::new(false));
        let active = cloak.clone();
        assert!(f.world.with(f.system, move |s| s.begin_module_cloak(ship, ship, active, 0, 0, |_| true, None)).await.unwrap());
        assert!(f.world.after(f.system, 1100).await);
        assert_eq!(f.world.ball(f.system, ship).await.unwrap().cloak, 1);
        while scene.try_recv().is_ok() {}
        f.world.with(f.system, move |s| s.stop_module_cloak(ship, ship, &cloak)).await.unwrap();
        assert!(f.world.after(f.system, 1100).await);
        assert_eq!(f.world.ball(f.system, ship).await.unwrap().cloak, 0);
        let mut uncloak = false;
        let mut fx = false;
        while let Ok(delivery) = scene.try_recv() {
            let crate::space::SceneDelivery::Destiny(batch) = delivery else { continue };
            for payload in batch.payloads(false) {
                let Value::SharedBytes(bytes) = payload else { panic!("real Destiny payload") };
                let Value::Tuple(envelope) = marshal::loads(&bytes).unwrap() else { panic!("Destiny envelope") };
                let Value::Tuple(arguments) = &envelope[1] else { panic!("Destiny arguments") };
                let Value::List(events) = &arguments[0] else { panic!("Destiny events") };
                let mut contains_uncloak = false;
                for event in events {
                    let Value::Tuple(fields) = event else { panic!("Destiny event") };
                    let Value::Tuple(call) = &fields[1] else { panic!("Destiny call") };
                    if call[0].as_text().as_deref() == Some("UncloakBall") {
                        assert_eq!(call[1], Value::tuple([Value::Int(ship)]));
                        uncloak = true;
                        contains_uncloak = true;
                    }
                    if call[0].as_text().as_deref() == Some("OnSpecialFX") { fx = true; }
                }
                if contains_uncloak {
                    capture.notification("decloak", f.owner, "DoDestinyUpdate", arguments);
                }
            }
        }
        assert!(uncloak && fx, "the production stop path sends UncloakBall and its special effect");
        capture.finish();
        f.world.unobserve_wait(f.owner).await;
        super::depot::hit(&f.db, &f.world, f.system, ship, source, 1.0e12, source as u64).await;
        bounded("Observatory destruction", async {
            while space_items::get(&f.db, source).await.unwrap().is_some() { tokio::task::yield_now().await; }
        }).await;
        assert!(f.world.with(f.system, move |s| s.deployable(source).is_none()).await.unwrap());
    }).await;
}
