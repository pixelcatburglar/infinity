//! Typed policy compilation and retained package identity; no database required.
use super::*;
use super::super::{package_row, verify_row};

fn texts(lua: &Lua) -> BTreeMap<String, String> {
    super::super::messages(lua, include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/lua/content/ship_clone_bays/messages.lua")), &LuaConfig::default()).unwrap()
}

#[test]
fn shipped_policy_compiles_to_typed_values() {
    let lua = Lua::new();
    let policy = compile(&lua,
        include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/lua/content/ship_clone_bays/policy.lua")),
        include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/lua/content/ship_clone_bays/data/policy.json")),
        "2", texts(&lua), &LuaConfig::default()).unwrap();
    assert_eq!(policy.installation_fee().decimal(), "900000.00");
    assert_eq!((policy.installation_payee(), policy.invitation_ticks(), policy.landing_meters()),
        (Payee::InvitingCaptain, 120 * FILETIME_SECOND, 5000.0));
    assert_eq!(policy.recloner().unwrap().fuel_hold_order(), &[infinity_core::consts::FLAG_FLEET_HANGAR, infinity_core::consts::FLAG_CARGO]);
    assert!(REQUIRED_MESSAGES.iter().all(|key| policy.message(key).is_some_and(|text| !text.is_empty())));
}

#[test]
fn malformed_policy_exports_and_retained_identity_are_rejected() {
    let lua = Lua::new();
    let config = LuaConfig::default();
    let texts = texts(&lua);
    let policy = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/lua/content/ship_clone_bays/policy.lua"));
    let json = |version: &str, fee: &str, payee: &str, seconds: &str, meters: &str| format!(
        r#"{{"version":{version},"source":"t","installation_fee_isk":{fee},"installation_payee":{payee},"invitation_seconds":{seconds},"landing_meters":{meters}}}"#);
    let good = json("\"1\"", "1", "\"inviting_captain\"", "1", "0");
    assert!(compile(&lua, policy, good.as_bytes(), "1", texts.clone(), &config).unwrap().recloner().is_none());
    let bad_recloner = format!("{},\"recloner\":{{\"selection\":\"nearest\",\"tie_break\":\"carrier_module\",\"fuel_hold_order\":[\"cargo\",\"fleet_hangar\"],\"break_on_successful_action\":true}}}}", good.trim_end_matches('}'));
    assert!(compile(&lua, policy, bad_recloner.as_bytes(), "1", texts.clone(), &config).is_err());
    for bad in [
        json("\"2\"", "1", "\"inviting_captain\"", "1", "0"),
        json("\"1\"", "-1", "\"inviting_captain\"", "1", "0"),
        json("\"1\"", "1", "\"pirate\"", "1", "0"),
        json("\"1\"", "1", "\"inviting_captain\"", "0", "0"),
        json("\"1\"", "1", "\"inviting_captain\"", "9223372036854775807", "0"),
        json("\"1\"", "1", "\"inviting_captain\"", "1", "-1"),
        format!("{},\"extra\":1}}", good.trim_end_matches('}')),
    ] { assert!(compile(&lua, policy, bad.as_bytes(), "1", texts.clone(), &config).is_err()); }
    assert!(compile(&lua, b"return {}", good.as_bytes(), "1", texts.clone(), &config).is_err());
    assert!(compile(&lua, b"return {Compile=function() return {installation_fee_isk=1,installation_payee='inviting_captain',invitation_ticks=0,landing_meters=1} end}", good.as_bytes(), "1", texts.clone(), &config).is_err());
    let row = package_row(NAMESPACE.into(), "1".into(), Vec::new(), policy.to_vec(),
        retained_data(good.as_bytes(), b"return {}", &texts).unwrap()).unwrap();
    assert!(verify_row(&row, config.data_file_limit_bytes).is_ok());
    let mut tampered = (*row).clone();
    tampered.data[0] ^= 1;
    assert!(verify_row(&tampered, config.data_file_limit_bytes).is_err());
}
