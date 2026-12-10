//! Real external UUID warp, arrival and acceleration-gate navigation.
//! Position setup occurs outside the instance; room entry is never simulated.
use super::{Fixture, events::Events};
use super::super::{session, native, mto_capture::Capture};
use crate::services::exploration::dungeons::instances as engine;
use infinity_storage::dao::{dungeon_instances as dao, exploration};
use marshal::Value;
use serde_json::json;
use std::time::Duration;

pub(super) async fn expect(f: &Fixture, instance: &dao::Instance, events: &mut Events) {
    let pin = crate::lua::retained_content("mercenary_activities", &instance.content_version).unwrap();
    let policy = pin.mercenary_activities().unwrap();
    let definition = &policy.dungeons.sites[&instance.template_id];
    let members = dao::members(&f.resources.db, instance.site_id).await.unwrap();
    let site = exploration::lock_site(&f.resources.db, instance.site_id).await.unwrap().unwrap();
    let id = infinity_content::uuid_text::parse(&instance.activity_id, infinity_content::uuid_text::Case::Lowercase).unwrap();
    let identity = json!({"mode": "_MODE_EXTERNAL_ACTIVITY", "activity_id": instance.activity_id});
    for completed in 0..=definition.waves.len() {
        // clear() kills members in the durable plan's order, one target at a
        // time. Freeze each remaining-type suffix before any paid weapon fire.
        let required=if completed==definition.waves.len() {Vec::new()}else{
            members.iter().filter(|member|member.wave_key==definition.waves[completed].key&&!member.dead).collect::<Vec<_>>()
        };
        for removed in 0..=required.len() {
            let targets=required[removed..].iter().map(|member|i64::from(member.type_id))
                .collect::<std::collections::BTreeSet<_>>().into_iter().collect::<Vec<_>>();
            let current = completed + usize::from(!targets.is_empty());
            let values = Value::dict([("current_wave", Value::Int(current as i64)),
                ("total_waves", Value::Int(definition.waves.len() as i64)),
                ("primary_targets", Value::list(targets.iter().copied().map(Value::Int)))]);
            let projection = json!({"current_wave": current, "total_waves": definition.waves.len(), "primary_targets": targets});
            events.event("OnDungeonValues", vec![Value::Int(definition.id), values.clone()],
                json!({"dungeon_id": definition.id, "values": projection}),
                json!({"dungeon_id": definition.id, "room_id": definition.waves[0].room, "instance": identity, "context": projection}));
            if current <= 1 {
                for room in &definition.rooms {
                    let position: [f64; 3] = std::array::from_fn(|axis| site.pos[axis] + room.arrival[axis]);
                    events.event("OnEnteringDungeonRoom", vec![Value::Int(definition.id), Value::Int(room.id),
                        Value::tuple(position.into_iter().map(Value::Float)), engine::identifier(id), values.clone()],
                        json!({"dungeon_id": definition.id, "room_id": room.id, "room_position": position, "instance": identity, "values": projection}),
                        json!({"dungeon_id": definition.id, "room_id": room.id, "instance": identity, "context": projection}));
                }
            }
        }
    }
    events.event("OnDungeonCompleted", vec![Value::Int(definition.id)], json!({"dungeon_id": definition.id}),
        json!({"dungeon_id": definition.id, "room_id": definition.waves[0].room, "instance": identity,
            "context": {"current_wave": definition.waves.len(), "total_waves": definition.waves.len(), "primary_targets": []}}));
    events.event("OnExitingDungeon", vec![Value::Int(definition.id)], json!({"dungeon_id": definition.id}), json!({"current": null}));
}

pub(super) async fn enter(f: &Fixture, c: &mut crate::client::Client,
    instance: &dao::Instance, capture: &mut Capture, label: &str, owner: bool) {
    let system = instance.system_id;
    let site = exploration::lock_site(&f.resources.db, instance.site_id).await.unwrap().unwrap();
    let start = [site.pos[0] - 1_000_000.0, site.pos[1], site.pos[2]];
    session::place(f, c, system, start).await;
    if owner {
        // Reauthenticate the same public application after real session travel.
        let gateway = super::initial::gateway(f);
        let capacity = crate::lua::current_mercenary_activities().unwrap().capacity;
        capture.response(&gateway, super::initial::request("GetCapacity", None, None),
            c.login.user_id, c.session.int("charid").unwrap(), &format!("{label}/application-capacity"),
            200, json!(capacity)).await;
    }
    let id = infinity_content::uuid_text::parse(&instance.activity_id, infinity_content::uuid_text::Case::Lowercase).unwrap();
    let args = if owner { vec![Value::str("externalDungeon"), engine::identifier(id)] }
        else { vec![Value::str("scan"), Value::str(&instance.activity_id)] };
    let decoded = json!({"destination": "externalDungeon", "instance": {
        "mode": "_MODE_EXTERNAL_ACTIVITY", "activity_id": instance.activity_id}, "extra": []});
    native::call(c, "beyonce", "CmdWarpToStuff", &args, true, None, &Value::None).await.unwrap();
    if owner { capture.marshal(&format!("{label}/warp"), "marshal_call", "beyonce.CmdWarpToStuff", &args, decoded, json!({"current": null})); }
    let character = c.session.int("charid").unwrap();
    let ship = c.session.int("shipid").unwrap();
    let pin = crate::lua::retained_content("mercenary_activities", &instance.content_version).unwrap();
    let definition = &pin.mercenary_activities().unwrap().dungeons.sites[&instance.template_id];
    let room = definition.room(definition.entry).unwrap();
    let destination: [f64; 3] = std::array::from_fn(|axis| site.pos[axis] + room.arrival[axis]);
    tokio::time::timeout(Duration::from_secs(45), async {
        loop {
            if f.resources.world.with(system, move |s| s.pilot_ball(character).is_some_and(|ball|
                ball.id == ship && ball.mode != crate::space::MODE_WARP && crate::space::dist(s.sample_position(ship).unwrap(), destination) < 1000.0)).await.unwrap() { break; }
            assert!(f.resources.world.after(system, 100).await);
        }
    }).await.expect("actual UUID warp must arrive in the real lobby");
    let saved = dao::get(&f.resources.db, &instance.activity_id).await.unwrap().unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if dao::get(&f.resources.db, &instance.activity_id).await.unwrap().unwrap().entered_at.is_some() { break; }
            assert!(f.resources.world.after(system, 100).await);
        }
    }).await.expect("arrival, not accepted warp alone, admits the instance");
    if owner { assert!(saved.terminal.is_none()); }
}

async fn gate_id(f: &Fixture, c: &crate::client::Client, instance: &dao::Instance) -> i64 {
    let pin = crate::lua::retained_content("mercenary_activities", &instance.content_version).unwrap();
    let definition = &pin.mercenary_activities().unwrap().dungeons.sites[&instance.template_id];
    let kind = definition.room(definition.entry).unwrap().gates[0].object.type_id.unwrap();
    let ship = c.session.int("shipid").unwrap();
    f.resources.world.with(instance.system_id, move |s| {
        let position = s.sample_position(ship).unwrap();
        s.balls().filter(|b| b.type_id == kind).min_by(|a, b|
            crate::space::dist(position, a.pos).total_cmp(&crate::space::dist(position, b.pos))).unwrap().id
    }).await.unwrap()
}


pub(super) async fn gate(f: &Fixture, c: &mut crate::client::Client,
    instance: &dao::Instance, capture: &mut Capture, label: &str) {
    let pin = crate::lua::retained_content("mercenary_activities", &instance.content_version).unwrap();
    let definition = &pin.mercenary_activities().unwrap().dungeons.sites[&instance.template_id];
    let gate = &definition.room(definition.entry).unwrap().gates[0];
    let ship = c.session.int("shipid").unwrap();
    let system = instance.system_id;
    let gate_id = gate_id(f, c, instance).await;
    // A real out-of-range gate call must refuse; then ordinary approach reaches
    // its surface. No teleport or reduced gate range is used for convenience.
    let args = [Value::Int(gate_id)];
    let range = gate.range;
    let far = f.resources.world.with(system, move |s| {
        let a = s.sampled_ball(ship).unwrap(); let b = s.sampled_ball(gate_id).unwrap();
        crate::space::dist(a.pos, b.pos) - f64::from(a.radius) - f64::from(b.radius) > range
    }).await.unwrap();
    if far {
        assert!(native::call(c, "keeper", "ActivateAccelerationGate", &args, false, None, &Value::None).await.is_err());
        native::call(c, "beyonce", "CmdFollowBall", &[Value::Int(gate_id), Value::Float(0.0)], true, None, &Value::None).await.unwrap();
        super::loadout::propulsion(c, true).await;
        tokio::time::timeout(Duration::from_secs(75), async {
            loop {
                if f.resources.world.with(system, move |s| {
                    let a = s.sampled_ball(ship).unwrap(); let b = s.sampled_ball(gate_id).unwrap();
                    crate::space::dist(a.pos, b.pos) - f64::from(a.radius) - f64::from(b.radius) <= range
                }).await.unwrap() { break; }
                assert!(f.resources.world.after(system, 100).await);
            }
        }).await.expect("ordinary cruiser approach reaches the real gate surface range");
        super::loadout::propulsion(c, false).await;
    }
    native::call(c, "keeper", "ActivateAccelerationGate", &args, false, None, &Value::None).await.unwrap();
    capture.marshal(&format!("{label}/gate"), "marshal_call", "keeper.ActivateAccelerationGate", &args,
        json!({"gate_id": gate_id, "extra": []}), json!({"current": null}));
    // Preserve only traffic already captured from actual dispatch before a
    // possible timeout; expected events are never serialized as evidence.
    capture.save();
    let room = gate.destination;
    let site = exploration::lock_site(&f.resources.db, instance.site_id).await.unwrap().unwrap();
    let arrival = definition.room(room).unwrap().arrival;
    let destination: [f64; 3] = std::array::from_fn(|axis| site.pos[axis] + arrival[axis]);
    let bounds = definition.room(room).unwrap().bounds;
    let absolute_bounds: [[f64; 3]; 2] = std::array::from_fn(|edge|
        std::array::from_fn(|axis| site.pos[axis] + bounds[edge][axis]));
    let arrived = tokio::time::timeout(Duration::from_secs(45), async {
        loop {
            let arrived = f.resources.world.with(system, move |s| s.sampled_ball(ship).is_some_and(|ball|
                ball.mode != crate::space::MODE_WARP && crate::space::dist(ball.pos, destination) < 1000.0)).await.unwrap();
            if arrived && dao::get(&f.resources.db, &instance.activity_id).await.unwrap().unwrap().active_rooms.contains(&room) { break; }
            assert!(f.resources.world.after(system, 100).await);
        }
    }).await;
    if let Err(error) = arrived {
        let geometry = f.resources.world.with(system, move |s| {
            let raw = s.ball(ship).map(|ball| (ball.pos, ball.mode, ball.vel,
                crate::space::dist(ball.pos, destination), ball.radius, ball.last_ms, ball.max_vel, ball.goto));
            let sampled = s.sampled_ball(ship).map(|ball| (ball.pos, ball.mode, ball.vel,
                crate::space::dist(ball.pos, destination), ball.radius, ball.last_ms, ball.max_vel, ball.goto));
            let gate = s.sampled_ball(gate_id).map(|ball| (ball.pos, ball.mode, ball.vel, ball.radius));
            (raw, sampled, gate)
        }).await;
        let persisted = dao::get(&f.resources.db, &instance.activity_id).await
            .map(|row| row.map(|row| (row.active_rooms, row.terminal, row.entered_at)));
        capture.save();
        panic!("real gate arrival activates the combat room: {error:?}; system={system} ship={ship} gate={gate_id} room={room}; site_origin={:?} room_arrival_relative={arrival:?} room_arrival_absolute={destination:?} room_bounds_relative={bounds:?} room_bounds_absolute={absolute_bounds:?}; actor_raw_ship / actor_sampled_ship (pos,mode,vel,destination_gap,radius,last_ms,max_vel,goto) / sampled_gate={geometry:?}; SQL_active_rooms/terminal/entered_at={persisted:?}; Entering/Values=Missing observation at gate wait (delivery receiver is consumed by the scenario, not inferred here)", site.pos);
    }
}

pub(super) async fn exit(f: &Fixture, c: &mut crate::client::Client, instance: &dao::Instance) {
    let system = instance.system_id;
    let star = f.resources.sde.map.celestials(system).find(|body|
        body.group_id == Some(i64::from(infinity_core::consts::GROUP_SUN))).unwrap().item_id;
    native::call(c, "beyonce", "CmdWarpToStuff", &[Value::str("item"), Value::Int(star)], true, None, &Value::None).await.unwrap();
    let ship = c.session.int("shipid").unwrap();
    tokio::time::timeout(Duration::from_secs(45), async {
        let mut warped = false;
        loop {
            let ball = f.resources.world.ball(system, ship).await.expect("expiry never deletes a player's ship");
            warped |= ball.mode == crate::space::MODE_WARP;
            if warped && ball.mode != crate::space::MODE_WARP { break; }
            assert!(f.resources.world.after(system, 100).await);
        }
    }).await.expect("safe ordinary warp exit remains available");
}

pub(super) async fn enter_pair(f: &Fixture, owner: &mut crate::client::Client, other: &mut crate::client::Client,
    instance: &dao::Instance, capture: &mut Capture, label: &str) {
    enter(f,owner,instance,capture,label,true).await;
    gate(f,owner,instance,capture,label).await;
    enter(f,other,instance,capture,&format!("{label}-competitor"),false).await;
    gate(f,other,instance,capture,&format!("{label}-competitor")).await;
}
