//! Real Drop/claim and gateway resource reads, with optional original-client evidence.
//! Run alone against an isolated copy of the Lua scripts, supplied through the
//! normal configuration and INFINITY_SOV_RESOURCE_SOURCE_DIR pointing to that copy.
use std::{path::{Path, PathBuf}, sync::Arc};
use prost_reflect::{DynamicMessage, Value};
use serde_json::json;
use crate::{gateway::{self, message::{self, nested, sequential, set}, sov_resources::{PLANETS, VERSION, STARS, HUB}}, services::sovereignty::deploy::{self, DeployRequest}};
use super::{fixture::Fixture, scenarios};

pub(super) struct Restore { path: PathBuf, bytes: Vec<u8> }
impl Drop for Restore { fn drop(&mut self) { std::fs::write(&self.path, &self.bytes).expect("restore isolated resource policy"); } }
pub(super) fn resource_source()->(Restore,String) {
    let source_root=PathBuf::from(std::env::var_os("INFINITY_SOV_RESOURCE_SOURCE_DIR").expect("isolated Lua source copy required"));
    assert_ne!(source_root.canonicalize().unwrap(),Path::new(env!("CARGO_MANIFEST_DIR")).join("lua").canonicalize().unwrap());
    let path=source_root.join("content/sov_infrastructure/policy.lua");
    let bytes=std::fs::read(&path).unwrap();
    let original=String::from_utf8(bytes.clone()).unwrap();
    assert!(original.contains("major = 1"),"start with the shipped public resource version");
    (Restore {path,bytes},original)
}
impl Restore {
    pub(super) async fn publish_next(&self,original:&str) {
        std::fs::write(&self.path,original.replace("major = 1","major = 2")).unwrap();
        crate::lua::tests::daily_goals::reload().await;
    }
}
fn request(name: &str) -> DynamicMessage { DynamicMessage::new(message::message(name).unwrap()) }
fn payload(response: &infinity_wire::protocol::Response, name: &str, phase: &str) -> DynamicMessage {
    assert_eq!(response.status_code, 200, "phase={phase} request={name} status_message={}", response.status_message);
    DynamicMessage::decode(message::message(&format!("{}Response", name.strip_suffix("Request").unwrap())).unwrap(), response.payload.as_ref().unwrap().value.as_slice()).unwrap()
}
fn public_version(value: &DynamicMessage) -> serde_json::Value {
    let scalar = |name| value.get_field_by_name(name).unwrap().as_u32().unwrap();
    json!({"major":scalar("major"),"minor":scalar("minor"),"patch":scalar("patch"),"prerelease_tags":[],"build_tags":value.get_field_by_name("build_tags").unwrap().as_list().unwrap().iter().map(|v|v.as_str().unwrap()).collect::<Vec<_>>()})
}
fn expected_planets(definitions: &infinity_sde::sov_resources::Resources) -> serde_json::Value {
    json!({"planets":definitions.planets.iter().map(|row|json!({"id":row.planet,"power":row.power,"workforce":row.workforce,
        "reagents":row.reagents.iter().map(|r|json!({"type_id":r.type_id,"amount_per_period":r.amount_per_cycle,"period":r.cycle_period,"secure_ratio":r.secured_percentage as f64 / 100.0,"secure_capacity":r.secured_capacity,"insecure_capacity":r.unsecured_capacity})).collect::<Vec<_>>()
    })).collect::<Vec<_>>()})
}
fn save(root: &Path, name: &str, response: &infinity_wire::protocol::Response) {
    std::fs::write(root.join(name), &response.payload.as_ref().unwrap().value).unwrap();
}

pub(super) async fn run(f: &Fixture) {
    let (_restore,original)=resource_source();
    let gateway = gateway::Gateway::new(f.resources.db.clone(), f.resources.world.clone(), Arc::new(infinity_config::Config::default()));
    let call = |req: DynamicMessage, pilot: usize| {
        let gateway = gateway.clone(); let account = f.ids.account; let character = f.ids.characters[pilot];
        async move { gateway::sov_resources::tests::send(&gateway, &req, account, character).await }
    };
    let mut all = request(PLANETS);
    set(&mut all, "no_known_version", Value::Bool(true)).unwrap();
    let historical = call(all.clone(), 0).await;
    let old = payload(&historical, PLANETS, "initial definitions").get_field_by_name("version").unwrap().as_message().unwrap().clone();
    // A legitimate authored policy publication advances public semantic version;
    // retained facts must remain reachable without a static query or source file.
    _restore.publish_next(&original).await;
    let current = call(all, 0).await;
    let current_payload = payload(&current, PLANETS, "published definitions");
    let current_version = current_payload.get_field_by_name("version").unwrap().as_message().unwrap().clone();
    assert_eq!(current_version.get_field_by_name("major").unwrap().as_u32(), Some(2));
    let mut known = request(PLANETS);
    nested(&mut known, "known_version", current_version.clone()).unwrap();
    let not_modified = call(known, 0).await;
    assert_eq!(not_modified.status_code, 304); assert!(not_modified.payload.is_none());
    let mut old_request = request(VERSION);
    nested(&mut old_request, "version", old.clone()).unwrap();
    let old_response = call(old_request, 0).await;
    let old_payload = payload(&old_response, VERSION, "retained definitions");
    assert_eq!(old_payload.get_field_by_name("definitions"), current_payload.get_field_by_name("definitions"));
    let mut unknown = old.clone();
    set(&mut unknown, "major", Value::U32(0)).unwrap();
    let mut unknown_request = request(VERSION);
    nested(&mut unknown_request, "version", unknown.clone()).unwrap();
    let not_found = call(unknown_request, 0).await;
    assert_eq!(not_found.status_code, 404); assert!(not_found.payload.is_none());
    let stars = call(request(STARS), 0).await;
    let star_payload = payload(&stars, STARS, "star configurations");
    assert!(!star_payload.get_field_by_name("configurations").unwrap().as_list().unwrap().is_empty());
    let hub = deploy::deploy(f.resources.clone(), f.identity(0), DeployRequest { source_item_id:f.ids.sources[0], quantity:1, whose_behalf:None }).await.unwrap().item_id;
    scenarios::claim_for(f, hub, 0).await;
    let mut hub_request = request(HUB);
    sequential(&mut hub_request, "hub", u64::try_from(hub).unwrap()).unwrap();
    let resources = call(hub_request.clone(), 0).await;
    let hub_payload = payload(&resources, HUB, "claimed Hub resources");
    let power = hub_payload.get_field_by_name("power").unwrap();
    let power = power.as_message().unwrap();
    let workforce = hub_payload.get_field_by_name("workforce").unwrap();
    let workforce = workforce.as_message().unwrap();
    let star_power = f.resources.sde.map.celestials(f.ids.systems[0]).find_map(|c|f.resources.sde.sov_resources.stars.iter().find(|s|s.star==c.item_id).map(|s|s.power)).unwrap();
    assert_eq!(power.get_field_by_name("available").unwrap().as_u64(), Some(star_power as u64));
    assert_eq!(power.get_field_by_name("local_harvest").unwrap().as_u64(), Some(star_power as u64));
    assert_eq!(power.get_field_by_name("allocated").unwrap().as_u64(), Some(0));
    for field in ["available","allocated","local_harvest"] { assert_eq!(workforce.get_field_by_name(field).unwrap().as_u64(), Some(0)); }
    let forbidden = call(hub_request, 2).await;
    assert_eq!(forbidden.status_code, 403); assert!(forbidden.payload.is_none());
    if let Some(root) = std::env::var_os("INFINITY_SOV_RESOURCE_EVIDENCE_DIR") {
        let root = PathBuf::from(root); std::fs::create_dir_all(&root).unwrap();
        for (name,response) in [("planet_all.pb",&current),("planet_version.pb",&old_response),("star_all.pb",&stars),("hub.pb",&resources)] { save(&root,name,response); }
        let mut current_expected = expected_planets(&f.resources.sde.sov_resources);
        current_expected["version"] = public_version(&current_version);
        let manifest = json!({
            "planet_all":{"file":"planet_all.pb","expected":current_expected},
            "planet_version":{"file":"planet_version.pb","request_version":public_version(&old),"expected":expected_planets(&f.resources.sde.sov_resources)},
            "star_all":{"file":"star_all.pb","expected":{"stars":f.resources.sde.sov_resources.stars.iter().map(|s|json!({"id":s.star,"power":s.power})).collect::<Vec<_>>()}},
            "hub":{"file":"hub.pb","hub_id":hub,"expected":{"power_allocated":0,"power_available":star_power,"power_local_harvest":star_power,"workforce_allocated":0,"workforce_available":0,"workforce_local_harvest":0}},
            "not_modified":{"status":not_modified.status_code},"not_found":{"status":not_found.status_code,"request_version":public_version(&unknown)},"forbidden":{"status":forbidden.status_code}
        });
        std::fs::write(root.join("manifest.json"),serde_json::to_vec_pretty(&manifest).unwrap()).unwrap();
    }
}
