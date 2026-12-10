//! Authenticated resource restoration does not require an executable Lua host.
use super::*;
#[test]
fn disabled_resource_restore_keeps_exact_published_facts_and_identity() {
    let lua = Lua::new();
    let mut config = LuaConfig::default();
    let source = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/lua/content/sov_infrastructure/policy.lua"));
    let resources = Resources { planets: vec![infinity_sde::sov_resources::Planet { planet: 1, power: 2, workforce: 3, reagents: vec![] }], stars: vec![infinity_sde::sov_resources::Star { star: 4, power: 5 }] };
    let dataset = serde_json::to_vec(&resources).unwrap();
    let compiled = compile(&lua, source, &dataset, &config).unwrap();
    let data = retained_data(&dataset, &compiled).unwrap();
    let row = crate::lua::content::package_row(NAMESPACE.into(), compiled.package_version(), Vec::new(), source.to_vec(), data).unwrap();
    drop(lua);
    config.enabled = false;
    let restored = decode_retained(&row, &config).unwrap();
    assert_eq!(restored.resources, resources);
    assert_eq!(restored.package_version(), compiled.package_version());
    assert_eq!(restored.digest, sha256_hex(&dataset));
}
