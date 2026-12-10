//! Pre-action oracle for the real unscripted field Activate/Deactivate consumer.
use super::*;
use crate::services::tests::journal::{Capture, HIC_DEPLOYABLES, plan_call, scalar};
use serde_json::json;

pub(super) fn freeze(owner: i64, ship: i64, module: i64) -> Capture {
    let mut expected = Vec::new();
    let none = || json!({"type":"none"});
    plan_call(&mut expected, "activate", owner, "dogmaIM", "Activate",
        json!([module, "warpDisruptSphere", null, 1000]), none());
    let integer = |value| scalar("int", json!(value));
    let now = infinity_core::time::filetime_now();
    let time = json!({"type":"long", "min":now, "max":now + infinity_core::time::filetime_ticks_from_seconds(60)});
    let environment = json!({"type":"list", "items":[integer(module), integer(owner), integer(ship), none(), none(), {"type":"list","items":[]}, integer(i64::from(EFFECT_WARP_DISRUPT_SPHERE)), none()]});
    expected.push(json!({"id":"started", "kind":"notification", "stream":owner.to_string(), "service":"OnGodmaShipEffect", "expected":{"type":"tuple","items":[integer(module),integer(i64::from(EFFECT_WARP_DISRUPT_SPHERE)),time,integer(1),integer(1),environment,time,scalar("float",json!(1500.0)),integer(1000),none(),none()]}}));
    expected.push(json!({"id":"running", "kind":"state", "observed":{"caught":true,"immune_passed":true,"field_active":true}}));
    plan_call(&mut expected, "deactivate", owner, "dogmaIM", "Deactivate",
        json!([module, "warpDisruptSphere"]), none());
    expected.push(json!({"id":"stopped", "kind":"state", "observed":{"caught":false,"field_active":false,"signature_restored":true}}));
    Capture::freeze(HIC_DEPLOYABLES, "hic-field-lifecycle",
        "services::effects::interdiction::tests::sphere_activation_publishes_field_fx_and_restores_on_stop", expected)
}

pub(super) fn attribute_changed(events: &[(String, Vec<Value>)], ship: i64, old: f64, new: f64) -> bool {
    events.iter().filter(|(name, _)| name == "OnModuleAttributeChanges")
        .flat_map(|(_, args)| args.first().and_then(Value::items).unwrap_or(&[]))
        .filter_map(Value::items).any(|row| row.get(2) == Some(&Value::Int(ship))
            && row.get(3) == Some(&Value::Int(i64::from(ATTR_SIGNATURE_RADIUS)))
            && row.get(5).and_then(Value::as_float) == Some(new)
            && row.get(6).and_then(Value::as_float) == Some(old))
}
