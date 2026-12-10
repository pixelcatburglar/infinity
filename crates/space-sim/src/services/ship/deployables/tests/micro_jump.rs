//! Real cargo deployment and bound MMJU RPC flows. No synthetic clock changes:
//! activation and spool use the published startup component durations.
use super::*;
use crate::services::tests::journal::{Capture, HIC_DEPLOYABLES, plan_call};
use infinity_core::consts::dogma::{ATTR_AGILITY, ATTR_MASS, ATTR_MAX_VELOCITY, ATTR_SIGNATURE_RADIUS, ATTR_WARP_SCRAMBLE_STATUS, auxiliary::ATTR_SIGNATURE_RADIUS_BONUS_PERCENT};
use infinity_sde::space_components::remaining::Behaviour;
use serde_json::{json, Value as Json};

async fn launch(f: &mut Fixture, mobile: &MobileSender) -> (i64, i64, f64, f64) {
    crate::services::tests::fixture::park_clear_for_depot(&f.world, &f.sde, f.system, f.ship).await;
    let (type_id, activation, range, spool, max_mass) = f.sde.types.iter().filter_map(|ty| {
        let definition = f.sde.space_components.remaining(ty.type_id)?;
        let Behaviour::MicroJump { interaction_range_m, spool_ms, max_ship_mass } = definition.behaviour else { return None };
        Some((ty.type_id, definition.deploy.activate_seconds, interaction_range_m, spool_ms, max_ship_mass))
    }).min_by_key(|row| (row.1, row.0)).expect("published mobile micro jump unit");
    let requirements = infinity_social::skills::requirements::requirements(&f.sde, type_id).collect();
    crate::services::skills::gm::apply(&mut f.client, f.owner, infinity_social::skills::gm::Change::Set(requirements)).await.unwrap();
    let source = f.db.query_one("INSERT INTO game.items (type_id,owner_id,location_id,flag_id,quantity,singleton) VALUES ($1,$2,$3,$4,1,true) RETURNING item_id",
        &[&type_id, &f.owner, &f.ship, &FLAG_CARGO]).await.unwrap().get("item_id");
    let unit = crate::services::tests::fixture::native_drop_item(&mut f.client, f.system, source).await;
    let row = state(&f.db, unit).await;
    mobile.send((unit, Some((row.deployment_id, 0)))).unwrap();
    assert!(f.world.after(f.system, infinity_core::time::seconds_to_ms(activation as f64) + 1_000).await);
    // This fixture does not start the scheduler; dispatch its real due job.
    let job = super::depot::lifecycle_job(&f.db, &jobs::lifecycle_id(row.deployment_id, row.revision)).await;
    jobs::handle_lifecycle(f.db.clone(), f.world.clone(), job).await.unwrap();
    assert!(f.world.with(f.system, move |s| s.deployable(unit).is_some_and(|row| row.current.phase == super::super::PHASE_ACTIVE)).await.unwrap());
    (unit, spool, range, max_mass)
}

fn args(unit: i64) -> [Value; 3] {
    [Value::Int(unit), Value::str("microJumpDriver"), Value::str("StartMicroJumpDriveForShip")]
}

fn plan(expected: &mut Vec<Json>, id: &str, f: &Fixture, unit: i64, refused: bool) {
    let reply = if refused {
        json!({"type":"error","message":infinity_core::messages::MSG_CUSTOM_NOTIFY,
            "params":{"type":"dict","items":[[{"type":"text","value":"notify"},
                {"type":"unicode","value":infinity_core::messages::effects::MICRO_JUMP_BLOCKED}]]}})
    } else { json!({"type":"none"}) };
    let start = expected.len();
    plan_call(expected, id, f.owner, "beyonce", "CallComponentFromClient", json!([unit,"microJumpDriver","StartMicroJumpDriveForShip"]), reply);
    for row in &mut expected[start..] { row["bind_params"] = json!(f.system); }
}

async fn fitted(f: &Fixture, attribute: i32) -> f64 {
    let ship = f.ship;
    f.world.with(f.system, move |s| s.with_combat_fit(ship, |fit, key, _| fit.dogma.value(key, attribute))).await.flatten().unwrap()
}

async fn attribute(f: &Fixture, attribute: i32, value: f64) {
    infinity_storage::dao::items::dogma::set_override(&f.db, f.ship, attribute, value).await.unwrap();
    let (ship, owner) = (f.ship, f.owner);
    f.world.with(f.system, move |s| {
        let generation = s.combat_membership_generation(ship).unwrap();
        let patch = crate::services::fit::attributes::CommittedFitting::overridden_attributes(vec![(infinity_dogma::Key::Ship, attribute, Some(value))]);
        assert!(s.publish_fitting(ship, owner, generation, patch, vec![]));
    }).await.unwrap();
}

async fn move_to(f: &Fixture, position: [f64; 3]) {
    let ship = f.ship;
    f.world.with(f.system, move |s| s.set_ball_position(ship, position, |_, _| true)).await.unwrap();
    assert!(f.world.after(f.system, 1_100).await);
}

fn scalar(kind: &str, value: Json) -> Json { json!({"type":kind,"value":value}) }
fn sequence(kind: &str, items: Vec<Json>) -> Json { json!({"type":kind,"items":items}) }
fn stamped(name: &str, args: Vec<Json>, low: i64, high: i64) -> Json {
    sequence("tuple", vec![json!({"type":"long","min":low,"max":high}),
        sequence("tuple", vec![scalar("str", json!(name)), sequence("tuple", args)])])
}
fn slim_oracle(unit: i64, start: Json, low: i64, high: i64) -> Json {
    stamped("OnSlimItemChange", vec![scalar("long", json!(unit)),
        json!({"type":"slim-item","fields":[
            ["itemID",{"type":"long","value":unit}],["component_microJumpDriver",start]]})], low, high)
}
fn engage_oracle(ship: i64, start: bool, duration: i64, time: Json, low: i64, high: i64) -> Json {
    let none = || json!({"type":"none"});
    stamped("OnSpecialFX", vec![scalar("long", json!(ship)), none(), none(), none(), none(),
        scalar("str", json!("effects.MicroJumpDriveEngage")), scalar("bool", json!(false)),
        scalar("int", json!(i64::from(start))), scalar("int", json!(i64::from(start))),
        scalar("int", json!(duration)), scalar("int", json!(0)), time,
        scalar("int", json!(0)), none()], low, high)
}
fn destiny_oracle(unit: i64, ship: i64, spool: i64, destination: [f64; 3], kinematics: [f64; 3],
    low_time: i64, high_time: i64, low_stamp: i64, high_stamp: i64) -> Json {
    let start = json!({"type":"long","min":low_time,"max":high_time});
    let [speed, mass, agility] = kinematics;
    let motion = |name, value| stamped(name,
        vec![scalar("long", json!(ship)), scalar("float", json!(value))], low_stamp, high_stamp);
    json!({"type":"destiny-stream","events":[
        slim_oracle(unit,start.clone(),low_stamp,high_stamp),
        motion("SetMaxSpeed", speed), motion("SetBallMass", mass), motion("SetBallAgility", agility),
        engage_oracle(ship,true,spool,start.clone(),low_stamp,high_stamp),
        motion("SetMaxSpeed", speed), motion("SetBallMass", mass), motion("SetBallAgility", agility),
        stamped("SetBallPosition",vec![scalar("long",json!(ship)),
            scalar("float",json!(destination[0])),scalar("float",json!(destination[1])),
            scalar("float",json!(destination[2]))],low_stamp,high_stamp),
        slim_oracle(unit,json!({"type":"none"}),low_stamp,high_stamp),
        engage_oracle(ship,false,0,start,low_stamp,high_stamp)
    ]})
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with real SDE; run this exact test in its own process"]
async fn mmju_rpc_spools_and_jumps() {
    start_content_host().await;
    owned_case(|mut f, _, mobile| async move {
        let (unit, spool_ms, _, _) = launch(&mut f, &mobile).await;
        let ship = f.ship;
        let before = f.world.ball(f.system, ship).await.unwrap().pos;
        let signature = fitted(&f, ATTR_SIGNATURE_RADIUS).await;
        let kinematics = [fitted(&f, ATTR_MAX_VELOCITY).await, fitted(&f, ATTR_MASS).await,
            fitted(&f, ATTR_AGILITY).await];
        let type_id = f.world.ball(f.system, unit).await.unwrap().type_id;
        let bonus = f.sde.types.attribute(type_id, ATTR_SIGNATURE_RADIUS_BONUS_PERCENT).unwrap();
        let online = f.world.online_session(f.owner);
        let (notify, mut notifications) = tokio::sync::mpsc::unbounded_channel();
        f.client.notify_tx = notify.clone();
        f.world.register_pilot(f.owner, notify);
        f.world.set_online_session(f.owner, online);
        let (destiny, mut scene) = tokio::sync::mpsc::unbounded_channel();
        f.world.observe(f.system, f.client.login.client_id, ship, destiny).await.unwrap();
        assert!(f.world.after(f.system, 1_100).await);
        while scene.try_recv().is_ok() {}
        let (low, stamp, destination) = f.world.with(f.system, move |s| {
            let ball = s.ball(ship).unwrap();
            assert_eq!(ball.vel, [0.0; 3], "freeze the stationary source before relative relocation");
            let destination = crate::space::add(ball.pos,
                crate::space::scale(s.heading(ship).unwrap(), infinity_core::consts::deployables::MICRO_JUMP_DISTANCE_M));
            (infinity_core::time::filetime_from_unix_ms(s.now_ms()), s.current_time(), destination)
        }).await.unwrap();
        let high = low + infinity_core::time::filetime_ticks_from_seconds(10);
        let mut expected = vec![];
        plan(&mut expected, "activate", &f, unit, false);
        expected.push(json!({"id":"spooled","kind":"state","observed":{"filetime":true,"signature":true,"pending":true}}));
        expected.push(json!({"id":"signature","kind":"notification","stream":f.owner.to_string(),
            "service":"OnModuleAttributeChanges","expected":{"type":"tuple","items":[{"type":"list","items":[
                {"type":"tuple","items":[{"type":"text","value":"OnModuleAttributeChange"},
                    {"type":"int","value":f.owner},{"type":"int","value":ship},
                    {"type":"int","value":ATTR_SIGNATURE_RADIUS},{"type":"long","min":low,"max":high},
                    {"type":"float","value":signature*(1.0+bonus/100.0)},
                    {"type":"float","value":signature},{"type":"none"}]}
            ]}]}}));
        expected.push(json!({"id":"destiny","kind":"notification","stream":f.owner.to_string(),
            "service":"DoDestinyUpdate","expected":destiny_oracle(unit,ship,spool_ms,destination,kinematics,
                low,high,stamp,stamp+spool_ms/1_000+10)}));
        expected.push(json!({"id":"jumped","kind":"state","observed":{"distance_m":100000,"signature_restored":true,"slim_cleared":true,"pending":false}}));
        let mut capture = Capture::freeze(HIC_DEPLOYABLES, "micro-jump-success", "services::ship::deployables::tests::micro_jump::mmju_rpc_spools_and_jumps", expected);
        let binding = Value::Int(f.system);
        assert_eq!(capture.call(&mut f.client, "activate", "beyonce", "CallComponentFromClient", &args(unit), Some(&binding)).await.unwrap(), Value::None);
        let (event, values) = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let (event, values) = notifications.recv().await.unwrap();
                if event == "OnModuleAttributeChanges" && values.first().and_then(Value::items).is_some_and(|rows|
                    rows.iter().filter_map(Value::items).any(|row| row.get(2) == Some(&Value::Int(ship))
                        && row.get(3) == Some(&Value::Int(i64::from(ATTR_SIGNATURE_RADIUS))))) { break (event, values); }
            }
        }).await.expect("signature bloom notification");
        capture.notification("signature", f.owner, &event, &values);
        let started = f.world.ball(f.system, unit).await.unwrap().slim.iter().find(|(key, _)| *key == "component_microJumpDriver").unwrap().1.as_int().unwrap();
        let pending = f.world.with(f.system, move |s| s.micro_jump_spools.contains_key(&ship)).await.unwrap();
        capture.state("spooled", json!({"filetime":(low..=high).contains(&started),"signature":(fitted(&f,ATTR_SIGNATURE_RADIUS).await-signature*(1.0+bonus/100.0)).abs()<1e-6,"pending":pending}));
        assert!(f.world.after(f.system, spool_ms as u64 + 2_000).await);
        let after = f.world.ball(f.system, ship).await.unwrap().pos;
        let cleared = f.world.ball(f.system, unit).await.unwrap().slim.iter().any(|(key, value)| *key == "component_microJumpDriver" && matches!(value, Value::None));
        let pending = f.world.with(f.system, move |s| s.micro_jump_spools.contains_key(&ship)).await.unwrap();
        let distance = crate::space::dist(before, after);
        assert!((distance-100_000.0).abs()<1e-6);
        capture.state("jumped", json!({"distance_m":distance.round() as i64,"signature_restored":(fitted(&f,ATTR_SIGNATURE_RADIUS).await-signature).abs()<1e-6,"slim_cleared":cleared,"pending":pending}));
        let mut payloads = Vec::new();
        while let Ok(delivery) = scene.try_recv() {
            if let crate::space::SceneDelivery::Destiny(batch) = delivery {
                payloads.extend(batch.payloads(false));
            }
        }
        assert!(!payloads.is_empty(), "retain the complete observed Destiny stream");
        capture.destiny_stream("destiny", f.owner, &payloads);
        capture.finish();
    }).await;
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with real SDE; run this exact test in its own process"]
async fn mmju_rpc_refuses_mass_range_scram_and_interrupts() {
    start_content_host().await;
    owned_case(|mut f, _, mobile| async move {
        let (unit, spool_ms, range, max_mass) = launch(&mut f, &mobile).await;
        let (ship, system) = (f.ship, f.system);
        let original = f.world.ball(system, ship).await.unwrap().pos;
        let mass = fitted(&f, ATTR_MASS).await;
        let signature = fitted(&f, ATTR_SIGNATURE_RADIUS).await;
        let mut expected = vec![];
        for id in ["mass", "range", "scram"] { plan(&mut expected, id, &f, unit, true); }
        plan(&mut expected, "activate", &f, unit, false);
        plan(&mut expected, "duplicate", &f, unit, true);
        expected.push(json!({"id":"scram-interrupted","kind":"state","observed":{"no_jump":true,"signature_restored":true,"pending":false}}));
        plan(&mut expected, "restart", &f, unit, false);
        expected.push(json!({"id":"interrupted","kind":"state","observed":{"no_jump":true,"signature_restored":true,"pending":false}}));
        let mut capture = Capture::freeze(HIC_DEPLOYABLES, "micro-jump-refusals", "services::ship::deployables::tests::micro_jump::mmju_rpc_refuses_mass_range_scram_and_interrupts", expected);
        let binding = Value::Int(system);
        attribute(&f, ATTR_MASS, max_mass + 1.0).await;
        assert!(capture.call(&mut f.client,"mass","beyonce","CallComponentFromClient",&args(unit),Some(&binding)).await.is_err());
        attribute(&f, ATTR_MASS, mass).await;
        let far = crate::space::add(original, [range + 100_000.0, 0.0, 0.0]);
        move_to(&f, far).await;
        assert!(capture.call(&mut f.client,"range","beyonce","CallComponentFromClient",&args(unit),Some(&binding)).await.is_err());
        move_to(&f, original).await;
        attribute(&f, ATTR_WARP_SCRAMBLE_STATUS, 1.0).await;
        assert!(capture.call(&mut f.client,"scram","beyonce","CallComponentFromClient",&args(unit),Some(&binding)).await.is_err());
        attribute(&f, ATTR_WARP_SCRAMBLE_STATUS, 0.0).await;
        // The mass ceiling is inclusive, unlike the over-mass refusal above.
        attribute(&f, ATTR_MASS, max_mass).await;
        capture.call(&mut f.client,"activate","beyonce","CallComponentFromClient",&args(unit),Some(&binding)).await.unwrap();
        assert!(capture.call(&mut f.client,"duplicate","beyonce","CallComponentFromClient",&args(unit),Some(&binding)).await.is_err());
        attribute(&f, ATTR_WARP_SCRAMBLE_STATUS, 1.0).await;
        assert!(f.world.after(system, spool_ms as u64 + 2_000).await);
        let no_jump = crate::space::dist(original, f.world.ball(system,ship).await.unwrap().pos)<1e-6;
        let pending = f.world.with(system, move |s| s.micro_jump_spools.contains_key(&ship)).await.unwrap();
        capture.state("scram-interrupted",json!({"no_jump":no_jump,"signature_restored":(fitted(&f,ATTR_SIGNATURE_RADIUS).await-signature).abs()<1e-6,"pending":pending}));
        attribute(&f, ATTR_WARP_SCRAMBLE_STATUS, 0.0).await;
        attribute(&f, ATTR_MASS, mass).await;
        capture.call(&mut f.client,"restart","beyonce","CallComponentFromClient",&args(unit),Some(&binding)).await.unwrap();
        // The shared terminal hook must cancel before expiry/removal can retire the unit.
        f.world.remove_ball(system, unit).await;
        assert!(f.world.after(system, spool_ms as u64 + 2_000).await);
        let no_jump = crate::space::dist(original, f.world.ball(system,ship).await.unwrap().pos)<1e-6;
        let pending = f.world.with(system, move |s| s.micro_jump_spools.contains_key(&ship)).await.unwrap();
        capture.state("interrupted",json!({"no_jump":no_jump,"signature_restored":(fitted(&f,ATTR_SIGNATURE_RADIUS).await-signature).abs()<1e-6,"pending":pending}));
        capture.finish();
    }).await;
}
