//! Real TCP root-dispatch self-destruct flows on production system actors.
//! Mirrors menuFunctions.py, gameui.OnRemoteMessage and the slim menu checker.
//! Shared fixtures own game rows, session transports, policy setup and loss
//! teardown. Native evidence freezes independent fixture/clock expectations
//! before the first topic RPC; no packet is reconstructed from a result.
use super::*;
use super::packet_capture::{Capture, Plan, Policy, Peer, WAIT};
use super::safe_logoff::fixture::Rig;
use serde_json::{json, Value as Json};
use infinity_storage::dao::{characters::{selection, ship as locations}, items::{brain, creation, inventory, loading, persistent_debris, transfers}, killmails};
use crate::services::tests::fixture;

mod cancel;
mod authority;
mod loss;

const POLICY: Policy = Policy {
    directory: "SHIP_SELF_DESTRUCT_CAPTURE_DIR", source: "SHIP_SELF_DESTRUCT_SOURCE_RECEIPT",
    expectations: "SHIP_SELF_DESTRUCT_EXPECTATIONS_JSON",
    production_schema: "ship-self-destruct-production-capture-v1",
    expectations_schema: "ship-self-destruct-expectations-v1",
};
// Independent client-contract expectations, never copied out of production replies.
const INITIATED: &str = "SelfDestructInitiated";
const ABORTED: &str = "SelfDestructAborted2";
const IMMEDIATE: &str = "SelfDestructImmediate";
const INITIATED_OTHER: &str = "SelfDestructInitiatedOther";
const ABORTED_OTHER: &str = "SelfDestructAbortedOther2";
const IMMEDIATE_OTHER: &str = "SelfDestructImmediateOther";
const WRONG_SHIP: &str = infinity_core::messages::self_destruct::NOT_CURRENT_SHIP;
const COUNTDOWN: i64 = 120;
const ABORT_ADVANCE_SECONDS: i64 = 17;
const ABORT_ACTION_WINDOW_SECONDS: i64 = 10;
const ABORT_ACTION_WINDOW: std::time::Duration = std::time::Duration::from_secs(ABORT_ACTION_WINDOW_SECONDS as u64);

fn abort_interval() -> Json {
    // Enforced wall budget plus one alignment tick, independent of any reply.
    json!({"$integer":{
        "min":infinity_core::time::filetime_ticks_from_seconds(COUNTDOWN-ABORT_ADVANCE_SECONDS-ABORT_ACTION_WINDOW_SECONDS-1),
        "max":infinity_core::time::filetime_ticks_from_seconds(COUNTDOWN-ABORT_ADVANCE_SECONDS)}})
}

async fn bounds(rig: &Rig) -> Json {
    let now=rig.world.with(rig.system,|s|s.safe_logoff_sim_time()).await.unwrap();
    // Includes subsequent starts after deliberately advanced cancellation clocks.
    json!({"min":now+infinity_core::time::filetime_ticks_from_seconds(COUNTDOWN),
        "max":now+infinity_core::time::filetime_ticks_from_seconds(COUNTDOWN*4)})
}
async fn start_plan(plan: &mut Plan, id: &str, peer: &Peer, ship: i64, index: usize, bounds: &Json, rig: &Rig) -> i32 {
    let type_id=inventory::type_id(&rig.db,ship).await.unwrap().unwrap();
    let name=rig.sde.types.get(type_id).unwrap().name.as_deref().unwrap();
    plan.rpc(id,peer.account,"SelfDestruct",json!([ship]),Json::Null);
    plan.slim(peer.account,index,ship,bounds.clone());
    plan.notice(peer.account,index+1,"OnRemoteMessage",json!([INITIATED,{"what":name,"when":COUNTDOWN}]));
    type_id
}
fn abort_plan(plan: &mut Plan, id: &str, peer: &Peer, ship: i64, index: usize) {
    plan.rpc(id,peer.account,"AbortSelfDestruct",json!([ship]),Json::Null);
    plan.slim(peer.account,index,ship,Json::Null);
    plan.notice(peer.account,index+1,"OnRemoteMessage",json!([ABORTED,{"timeLeft":abort_interval()}]));
}
async fn rpc(peer: &mut Peer, capture: &mut Capture, id: &str, method: &str, args: Vec<Value>) -> Packet {
    peer.request("ship",method,args,capture.call_id(id,peer.account),Some((id,capture))).await
}
async fn until(peer: &mut Peer, capture: &mut Capture, id: &str, kind: &str) {
    tokio::time::timeout(WAIT,async {
        while !capture.has_record(id,kind,peer.account) { peer.read(Some(&mut *capture)).await.expect("EOF before evidence"); }
    }).await.expect("missing self-destruct wire evidence");
}
async fn advance(rig: &Rig, seconds: i64) {
    rig.world.with(rig.system,move |s|crate::space::system::tests::events::advance_simulation(s,seconds)).await.unwrap();
}
async fn current_ship_exists(rig: &Rig, index: usize, ship: i64) -> bool {
    selection::ship_id(&rig.db,rig.ships[index].character).await.unwrap()==Some(ship)
        && inventory::type_id(&rig.db,ship).await.unwrap().is_some()
        && rig.world.ball(rig.system,ship).await.is_some()
}
fn resume(result: std::thread::Result<()>) { if let Err(error)=result { std::panic::resume_unwind(error); } }

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; one exact per process"]
async fn abort_and_departure_keep_hulls_alive_past_deadline() { Box::pin(cancel::scenario()).await; }

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; one exact per process"]
async fn authority_and_safe_logoff_are_fenced() { Box::pin(authority::scenario()).await; }

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; one exact per process"]
async fn hull_and_capsule_expiry_use_real_loss() { Box::pin(loss::scenario()).await; }
