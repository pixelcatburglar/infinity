//! Shipped policy compilation and invalid economic-content refusal.
use super::*;
#[test]
fn retained_policy_compilation_preserves_economic_terms() {
    let lua = Lua::new();
    let config = LuaConfig::default();
    let source = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/lua/content/skyhooks/policy.lua"));
    let data = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/lua/content/skyhooks/data/policy.json"));
    let first = compile(&lua, source, data, "1", &config).unwrap();
    let frozen = retained_data(&lua, source, data.to_vec(), &first.version, &config).unwrap();
    let reopened = rebuild(&lua, source, &frozen, &first.version, &config).unwrap();
    assert_eq!(first, reopened);
    let selected = compile(&lua, b"return { Compile = function(input) input.acquire_fee_isk = input.acquire_fee_isk + 1; return input end }", data, "1", &config).unwrap();
    assert_eq!(selected.acquire_fee_isk, first.acquire_fee_isk + 1);
    let row = crate::lua::content::package_row(NAMESPACE.into(), first.version.clone(), Vec::new(), source.to_vec(), frozen).unwrap();
    drop(lua);
    let disabled = decode_retained(&row, &config).unwrap();
    assert_eq!(first, disabled);
    assert!(first.window_mean_seconds > first.window_duration_seconds);
    assert!(first.hostile_link_seconds > first.friendly_link_seconds);
    let mut invalid: serde_json::Value = serde_json::from_slice(data).unwrap();
    invalid["friendly_link_seconds"] = serde_json::json!(0);
    assert!(compile(&Lua::new(), source, &serde_json::to_vec(&invalid).unwrap(), "1", &config).is_err());
}
