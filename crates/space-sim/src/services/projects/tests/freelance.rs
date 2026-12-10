//! Real freelance gateway consumers and independent pre-operation wire oracles.
//! Mirrors freelance project discovery, participation and station delivery clients.
//! Uses the shared gameplay scene and persistent project ledger; no synthetic
//! source events, response-derived economic expectations or inventory mocks.
mod queries_participation;
mod sources_terminal;
mod station_delivery;
mod oracle;
mod allocations;
mod definitions;

use super::*;
use infinity_core::consts::{FILETIME_DAY, FILETIME_SECOND};
use super::lifecycle::{client, ok, uuid};

const PROJECT: &str = "eve_public.freelance.project.api.";
const DEFINITION: &str = "eve_public.freelance.contributionmethod.definition.api.";
const DELIVERY: &str = "eve_public.freelance.contributionmethod.itemdelivery.api.";

fn project_request(method: &str, project: Option<&[u8; 16]>) -> DynamicMessage {
    let mut value = named(&format!("{PROJECT}{method}Request"));
    if let Some(project) = project { identifier(&mut value,"project",project); }
    value
}
fn currency(value: &mut DynamicMessage, units: i64, nanos: i32) {
    put(value,"units",P::I64(units)); put(value,"nanos",P::I32(nanos));
}
fn configuration(method: &str) -> DynamicMessage {
    let mut value = named("eve_public.freelance.contributionmethod.Configuration");
    nested(&mut value,"contribution_method",|id|put(id,"name",P::String(method.into())));
    nested(&mut value,"version",|version|put(version,"major",P::U32(1)));
    value
}
fn notice(scene: &Scene, id: &str, suffix: &str, project: &[u8;16], actor: usize,
    mut recipients: Vec<i64>, result: Value) -> Notice {
    recipients.sort_unstable(); recipients.dedup();
    let mut message = named(&format!("{PROJECT}{suffix}Notice"));
    identifier(&mut message,"project",project);
    Notice { id:id.into(),message,actor:scene.actor(actor),recipients,client:result }
}
fn audience(scene: &Scene, participants: &[usize]) -> Vec<i64> {
    let mut result=vec![scene.actor(0)]; result.extend(participants.iter().map(|pilot|scene.actor(*pilot)));
    result.sort_unstable();result.dedup();result
}
fn mutation(_scene: &Scene, id: &str, method: &str, native: &str, project: &[u8;16],
    pilot: usize, at: i64, selected: &str) -> Operation {
    let request=project_request(method,Some(project));let mut payload=response(&request);
    nested(&mut payload,selected,|_|{});
    ok(id,request,pilot,at,payload,client(native,json!({"project_id":uuid(project)}),Value::Null))
}
fn added(scene: &Scene, id: &str, project: &[u8;16], pilot: usize, count: u32, total: u32,
    participants: &[usize]) -> Notice {
    let mut result=notice(scene,id,"ParticipantAdded",project,pilot,audience(scene,participants),json!([uuid(project),count,total]));
    put(&mut result.message,"committed_participants",P::U32(count));
    put(&mut result.message,"total_participants",P::U32(total));result
}
fn removed(scene: &Scene,id: &str,project: &[u8;16],pilot: usize,count: u32,participants: &[usize]) -> Notice {
    let mut result=notice(scene,id,"ParticipantRemoved",project,pilot,audience(scene,participants),json!([uuid(project),count]));
    put(&mut result.message,"committed_participants",P::U32(count));result
}
fn freeze(scene: &Scene,name: &str,operations: &[Operation],extra: Vec<Value>) -> Capture {
    let mut records=operations.iter().flat_map(|operation|operation.records(scene)).collect::<Vec<_>>();
    records.extend(extra);
    let symbols=operations.iter().filter_map(|operation|operation.allocation.map(|(id,_,_)|(id,format!("{}.{}",operation.id,if operation.request.descriptor().full_name().starts_with(DELIVERY) {"delivery"}else{"project"})))).collect::<Vec<_>>();
    let borrowed=symbols.iter().map(|(id,symbol)|(*id,symbol.as_str())).collect::<Vec<_>>();
    for record in &mut records { symbolic(record,&borrowed); }
    Capture::freeze(name,"authored draft, actual pre-operation time, initial fixture identities, immutable static definitions and exact integer-cent rights",records)
}
fn child(exact: &str) -> bool {
    const KEY: &str="INFINITY_FREELANCE_PROJECTS_CHILD";
    if std::env::var_os(KEY).is_some(){return true;}
    let status=capture::child(exact).env(KEY,"1").status().unwrap();
    assert!(status.success(),"real freelance consumer child failed: {status}");false
}
fn now() -> i64 {
    let at=infinity_core::time::filetime_now();
    at-at.rem_euclid(10)
}
fn float(value:f64)->Value{json!({"ieee754":hex(&value.to_bits().to_be_bytes())})}
