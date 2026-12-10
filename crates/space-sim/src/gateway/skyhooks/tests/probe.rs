//! Ignored original-bytecode probe. Invokes current production encoders/math;
//! synthetic inputs and generated packets stay outside the repository.
use super::*;
use prost::Message;
use serde_json::{json, Value as Json};
use crate::services::skyhooks::production;

#[test]
#[ignore = "writes an explicitly selected external bytecode capture"]
fn skyhook_bytecode_probe() {
    let cases_path = std::env::var("SKYHOOK_PROBE_CASES").expect("SKYHOOK_PROBE_CASES");
    let output = std::env::var("SKYHOOK_PROBE_OUTPUT").expect("SKYHOOK_PROBE_OUTPUT");
    let cases_bytes = std::fs::read(cases_path).unwrap();
    let cases: Vec<Json> = serde_json::from_slice(&cases_bytes).unwrap();
    let mut results = Vec::with_capacity(cases.len());
    for case in &cases {
        let n = |key: &str| case[key].as_i64().unwrap();
        let definition = infinity_sde::sov_resources::Reagent { type_id: 9, cycle_period: n("period"), amount_per_cycle: n("amount"), secured_percentage: n("percentage"), secured_capacity: n("secure_capacity"), unsecured_capacity: n("surplus_capacity") };
        let mut current = StockRow { item_id: 100, type_id: 9, secure: n("secure"), surplus: n("surplus"), phase: 0, split_phase: 0, credit_num: 0, credit_den: 1, secure_credit_num: 0, secure_credit_den: 1 };
        let elapsed = infinity_core::time::filetime_ticks_from_seconds((n("now") - n("baseline")).max(0));
        production::advance(&mut current, &definition, elapsed).unwrap();
        let last_cycle = n("baseline") + (elapsed - current.phase) / infinity_core::consts::FILETIME_SECOND;
        let mut next = current.clone();
        production::advance(&mut next, &definition, infinity_core::time::filetime_ticks_from_seconds(definition.cycle_period) - current.phase).unwrap();
        results.push(json!({"id":case["id"], "simulation":[current.secure,current.surplus,last_cycle],
            "next_harvest":[json!(last_cycle+definition.cycle_period),json!(next.secure+next.surplus-current.secure-current.surplus),json!(next.secure+next.surplus>=definition.secured_capacity+definition.unsecured_capacity)],
            "next_amounts":[next.secure-current.secure,next.surplus-current.surplus]}));
    }
    let projection = projection();
    let mut get = message::response_for(GET).unwrap();
    wire::fill(&mut get, &projection, "workforce").unwrap();
    let mut packets = serde_json::Map::new();
    for (label, packet) in [
        ("get", get),
        ("planet_current", crate::gateway::sov_resources::tests::capture_planets(&projection.definitions)),
        ("all_local", wire::all_local_notice(projection.row.system_id, std::slice::from_ref(&projection)).unwrap()),
        ("definitions", wire::definitions_notice(&projection.row, &projection.definitions).unwrap()),
        ("simulations", wire::simulation_notice(&projection.row, &projection.stocks).unwrap()),
        ("activation", wire::activation_notice(&projection.row).unwrap()),
        ("workforce", wire::workforce_notice(&projection.row, &projection.definitions).unwrap()),
        ("scheduled", wire::window_notice(&projection.row, "Scheduled").unwrap()),
        ("started", wire::window_notice(&projection.row, "Started").unwrap()),
        ("ended", wire::window_notice(&projection.row, "Ended").unwrap()),
    ] {
        packets.insert(label.into(), json!({"type":packet.descriptor().full_name(),"bytes":packet.encode_to_vec()}));
    }
    let report = json!({"schema":"skyhook-current-production-probe-v1", "fixture":"synthetic-not-live-gameplay",
        "cases_sha256":infinity_core::hash::sha256_hex(&cases_bytes),
        "production_source_sha256":infinity_core::hash::sha256_hex(include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"),"/src/services/skyhooks/production.rs"))),
        "wire_source_sha256":infinity_core::hash::sha256_hex(include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"),"/src/gateway/skyhooks/wire.rs"))),
        "cases":cases,"results":results,"packets":packets,
        "expected":{"skyhook":projection.row.item_id,"planet":projection.row.planet_id,"system":projection.row.system_id,"workforce":42,"secure":2,"surplus":3,"digest":projection.definitions.digest}});
    std::fs::write(output, serde_json::to_vec_pretty(&report).unwrap()).unwrap();
}
