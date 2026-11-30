//! Compile and retained-package behavior for the shipped fields-deployables
//! policy; the shipped Lua source decides the routing, client data is never
//! copied.

use super::*;

const SOURCE: &[u8] = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/lua/content/fields_deployables/policy.lua"));
const AUTHORED: &[u8] = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/lua/content/fields_deployables/data/policy.json"));

#[test]
fn shipped_compile_routes_probe_groups_to_payload_families() {
    let definitions = compile(&Lua::new(), SOURCE, AUTHORED, &LuaConfig::default(), None).unwrap();
    // The published interdiction probe groups resolve to their families; an
    // unrelated group (scanner probes, group 479) has no routing.
    assert_eq!(definitions.payload_family(548), Some(PayloadFamily::WarpField));
    assert_eq!(definitions.payload_family(4088), Some(PayloadFamily::StasisPulse));
    assert_eq!(definitions.payload_family(479), None);
    assert!(definitions.extensions().is_some_and(|rule| rule.manual));
    for id in [33475,33700,33702,75815,75816,75817,76259,81951] {
        assert_eq!(definitions.tractor(id), Some(tractor::TargetFamily::Loot));
    }
    assert_eq!(definitions.tractor(56701), Some(tractor::TargetFamily::Corpse));
    assert_eq!(definitions.tractor(1), None);
    assert!(definitions.cyno(infinity_sde::space_components::cyno::TYPE_MOBILE_CYNOSURAL_BEACON));
    assert!(definitions.cyno(infinity_sde::space_components::cyno::TYPE_COVERT_MOBILE_CYNOSURAL_BEACON));
    assert!(definitions.cyno(infinity_sde::space_components::cyno::TYPE_MOBILE_CYNOSURAL_INHIBITOR));
    assert!(!definitions.cyno(1));
    let mut invalid: serde_json::Value = serde_json::from_slice(AUTHORED).unwrap();
    invalid["tractor_rules"]["automatic_salvage"] = serde_json::json!(true);
    assert!(compile(&Lua::new(), SOURCE, &serde_json::to_vec(&invalid).unwrap(), &LuaConfig::default(), None).is_err());
}

#[test]
fn invalid_authored_and_compiled_policies_are_rejected() {
    for data in [
        br#"{"version":"1","source":"t","payloads":{},"stasis_collection_id":27}"#.as_slice(),
        br#"{"version":"1","source":"t","payloads":{"548":"other"},"stasis_collection_id":27}"#.as_slice(),
        br#"{"version":"1","source":"t","payloads":{"548":"warp_field"},"stasis_collection_id":0}"#.as_slice(),
        br#"{"version":"1","source":"t","payloads":{"548":"warp_field","-4":"stasis_pulse"},"stasis_collection_id":27}"#.as_slice(),
    ] {
        assert!(compile(&Lua::new(), SOURCE, data, &LuaConfig::default(), None).is_err(), "{data:?}");
    }
    for source in [
        b"return {}".as_slice(),
        b"return { Compile = function() return 3 end }".as_slice(),
        b"return { Compile = function() return { payloads = {} } end }".as_slice(),
        b"return { Compile = function() return { payloads = { [548] = 'warp_field' } } end, Extra = function() end }".as_slice(),
    ] {
        assert!(compile(&Lua::new(), source, AUTHORED, &LuaConfig::default(), None).is_err());
    }
    // A referenced collection that does not exist in the SDE is refused; the
    // real shape check is the Minimum/PostPercent/maxVelocity rule.
    assert!(compile(&Lua::new(), SOURCE, AUTHORED, &LuaConfig::default(), Some(&infinity_sde::testing::empty(crate::sde::dbuff::BINDING_BYTES, crate::tests::SUPER_WEAPON_CONTENT))).is_err());
}
#[test]
fn stasis_collection_must_be_the_published_web() {
    let row = |data: &str| infinity_sde::rows::dbuff::Row { key: Some("27".into()), data: data.into() };
    let exact = r#"{"_key":27,"aggregateMode":"Minimum","operationName":"PostPercent","itemModifiers":[{"dogmaAttributeID":37}]}"#;
    let extra = r#"{"_key":27,"aggregateMode":"Minimum","operationName":"PostPercent","itemModifiers":[{"dogmaAttributeID":37},{"dogmaAttributeID":9}]}"#;
    let accepted = crate::sde::dbuff::fixture::collections(vec![row(exact)]).unwrap();
    let collection = accepted.get(27).unwrap();
    assert_eq!(collection.aggregate, infinity_sde::dbuff::DbuffAggregate::Minimum);
    assert_eq!(collection.modifiers.len(), 1);
    assert_eq!(collection.modifiers[0].modifier.op, infinity_core::consts::dogma::operations::OP_POST_PERCENT);
    assert_eq!(collection.modifiers[0].modifier.modified, infinity_core::consts::dogma::ATTR_MAX_VELOCITY);
    let rejected = crate::sde::dbuff::fixture::collections(vec![row(extra)]).unwrap();
    assert_ne!(rejected.get(27).unwrap().modifiers.len(), 1);
    let mut sde = infinity_sde::testing::empty(crate::sde::dbuff::BINDING_BYTES, crate::tests::SUPER_WEAPON_CONTENT);
    infinity_sde::testing::types::add_groups(&mut sde, &[548, 4088]);
    sde.dbuffs = accepted;
    assert!(compile(&Lua::new(), SOURCE, AUTHORED, &LuaConfig::default(), Some(&sde)).is_ok());
}
#[test]
fn retained_package_recompiles_and_keeps_pinned_definitions() {
    let lua = Lua::new();
    let row = super::super::package_row(NAMESPACE.to_owned(), "1".to_owned(), Vec::new(), SOURCE.to_vec(), AUTHORED.to_vec()).unwrap();
    let package = super::super::build_package(&lua, row.clone(), &LuaConfig::default(), &infinity_sde::testing::empty(crate::sde::dbuff::BINDING_BYTES, crate::tests::SUPER_WEAPON_CONTENT),
        super::super::daily_goals::model::ValidationContext::Retained, None).unwrap();
    let definitions = package.fields_deployables().expect("fields domain");
    let pinned = std::sync::Arc::clone(definitions);
    assert_eq!(definitions.payload_family(548), Some(PayloadFamily::WarpField));
    assert_eq!(definitions.payload_family(4088), Some(PayloadFamily::StasisPulse));
    assert!(definitions.extensions().is_some_and(|rule| rule.manual));
    let _reloaded = compile(&Lua::new(), SOURCE, AUTHORED, &LuaConfig::default(), None).unwrap();
    assert_eq!(pinned.stasis_collection_id(), 27);
    assert_eq!(pinned.tractor(56701), Some(tractor::TargetFamily::Corpse));
    // Tampered retained bytes fail the stored-identity checks instead of rebuilding.
    let mut tampered = (*row).clone();
    tampered.identity.fingerprint = vec![0; 32];
    assert!(super::super::build_package(&lua, std::sync::Arc::new(tampered), &LuaConfig::default(),
        &infinity_sde::testing::empty(crate::sde::dbuff::BINDING_BYTES, crate::tests::SUPER_WEAPON_CONTENT), super::super::daily_goals::model::ValidationContext::Retained, None).is_err());
}

#[test]
fn retained_probe_only_package_rebuilds_and_current_package_requires_lifecycle() {
    let probe_only = br#"{"version":"1","source":"authored interdictor probe payload policy","payloads":{"548":"warp_field","4088":"stasis_pulse"},"stasis_collection_id":27}"#;
    let retained = compile(&Lua::new(), SOURCE, probe_only, &LuaConfig::default(), None).unwrap();
    assert!(!retained.lifecycle());
    assert_eq!(retained.tractor(33475), None);
    assert_eq!(retained.payload_family(548), Some(PayloadFamily::WarpField));
    let missing = br#"{"version":"1-lifecycle","source":"authored interdictor probe payload policy","payloads":{"548":"warp_field"},"stasis_collection_id":27}"#;
    assert!(compile(&Lua::new(), SOURCE, missing, &LuaConfig::default(), None).is_err());
    let text = br#"{"version":"beta","source":"authored interdictor probe payload policy","payloads":{"548":"warp_field"},"stasis_collection_id":27,"lifecycle":{"supported":true,"interaction_extensions":true,"qualifying":"manual_anchor_lift"}}"#;
    let version = compile(&Lua::new(), SOURCE, text, &LuaConfig::default(), None).unwrap();
    assert!(version.extensions().is_some_and(|rule| rule.manual));
    assert!(version.depot().is_none(), "a lifecycle package without depot rules still compiles");
    let depot_text = br#"{"version":"beta","source":"authored interdictor probe payload policy","payloads":{"548":"warp_field"},"stasis_collection_id":27,"lifecycle":{"supported":true,"interaction_extensions":true,"qualifying":"manual_anchor_lift","depot":{"expiry_destroy_all":true,"can_lifetime_seconds":7200,"renewal":"owner_view_or_actual_mutation"}}}"#;
    let depot = compile(&Lua::new(), SOURCE, depot_text, &LuaConfig::default(), None).unwrap();
    assert!(depot.depot().is_some_and(|depot| depot.expiry_destroy_all && depot.can_lifetime_seconds == 7200 && depot.renewal == DepotRenewal::OwnerViewOrActualMutation));
}

#[test]
fn lifecycle_compiler_accepts_manual_anchor_lift_and_refuses_damage() {
    let accepted = br#"{"version":"beta","source":"probe","payloads":{"548":"warp_field"},"stasis_collection_id":27,"lifecycle":{"supported":true,"interaction_extensions":true,"qualifying":"manual_anchor_lift","depot":{"expiry_destroy_all":true,"can_lifetime_seconds":7200,"renewal":"owner_view_or_actual_mutation"}}}"#;
    assert!(compile(&Lua::new(), SOURCE, accepted, &LuaConfig::default(), None).is_ok());
    let refused = br#"{"version":"beta","source":"probe","payloads":{"548":"warp_field"},"stasis_collection_id":27,"lifecycle":{"supported":true,"interaction_extensions":true,"qualifying":"damage"}}"#;
    assert!(compile(&Lua::new(), SOURCE, refused, &LuaConfig::default(), None).is_err());
}

#[test]
fn ordinary_policy_requires_fields_and_uses_strict_next_utc_boundary() {
    use infinity_core::consts::{FILETIME_DAY, FILETIME_HOUR};
    let definitions = compile(&Lua::new(), SOURCE, AUTHORED, &LuaConfig::default(), None).unwrap();
    let policy = definitions.ordinary().unwrap();
    let boundary = FILETIME_DAY + policy.physical_expiry_utc_hour * FILETIME_HOUR;
    assert_eq!(policy.physical_deadline(boundary - 1), Some(boundary));
    assert_eq!(policy.physical_deadline(boundary), Some(boundary + FILETIME_DAY));
    assert_eq!(policy.physical_deadline(boundary + 1), Some(boundary + FILETIME_DAY));
    assert_eq!(policy.physical_deadline(i64::MAX), None);
    let secure = policy.secure.unwrap();
    assert_eq!(secure.lifetime_seconds, 2_592_000);
    assert_eq!(secure.max_security, 0.7);
    let mut retained: serde_json::Value = serde_json::from_slice(AUTHORED).unwrap();
    retained["version"] = serde_json::Value::String("4-automatic-tractors".into());
    retained["lifecycle"]["ordinary"].as_object_mut().unwrap().remove("secure");
    let retained = compile(&Lua::new(), SOURCE, &serde_json::to_vec(&retained).unwrap(), &LuaConfig::default(), None).unwrap();
    assert!(retained.ordinary().unwrap().secure.is_none());
    let mut authored: serde_json::Value = serde_json::from_slice(AUTHORED).unwrap();
    let mut missing_secure = authored.clone();
    missing_secure["lifecycle"]["ordinary"].as_object_mut().unwrap().remove("secure");
    assert!(compile(&Lua::new(), SOURCE, &serde_json::to_vec(&missing_secure).unwrap(), &LuaConfig::default(), None).is_err());
    authored["lifecycle"]["ordinary"].as_object_mut().unwrap().remove("physical_expiry_utc_hour");
    assert!(compile(&Lua::new(), SOURCE, &serde_json::to_vec(&authored).unwrap(), &LuaConfig::default(), None).is_err());
    authored["lifecycle"].as_object_mut().unwrap().remove("ordinary");
    assert!(compile(&Lua::new(), SOURCE, &serde_json::to_vec(&authored).unwrap(), &LuaConfig::default(), None).is_err());
}
