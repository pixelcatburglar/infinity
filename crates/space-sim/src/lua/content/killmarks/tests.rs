//! Closed compiler shape and authored-data validation.
use super::*;
const SOURCE: &[u8] = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/lua/content/auto_killmarks/policy.lua"));
const DATA: &[u8] = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/lua/content/auto_killmarks/data/policy.json"));

#[test]
fn authored_policy_compiles_and_rejects_malformed_inputs() {
    let config = LuaConfig::default();
    let definitions = compile(&Lua::new(), SOURCE, DATA, "1", &config, None).unwrap();
    assert_eq!(definitions.excluded_victim_groups, [29, 31, 237]);
    assert_eq!(definitions.increment, 1);
    let data = std::str::from_utf8(DATA).unwrap();
    for invalid in [data.replace("[29, 31, 237]", "[29, 29]"), data.replace("\"natural\"", "\"gm\""), data.replace("\"increment\": 1", "\"increment\": 2"), data.replace("\"version\": \"1\"", "\"version\": 1"), "{".to_owned()] {
        assert!(compile(&Lua::new(), SOURCE, invalid.as_bytes(), "1", &config, None).is_err());
    }
    for source in [b"return {".as_slice(), b"return {}".as_slice(), b"return { Compile = function() return 1 end }".as_slice(), b"return { Compile = function(i) i.authored.increment=2; return i.authored end }".as_slice(), b"return { Compile = function(i) return i.authored end, Extra = true }".as_slice()] {
        assert!(compile(&Lua::new(), source, DATA, "1", &config, None).is_err());
    }
    assert!(compile(&Lua::new(), SOURCE, DATA, "2", &config, None).is_err());
    assert!(compile(&Lua::new(), SOURCE, DATA, "1", &config, Some(&infinity_sde::testing::empty(crate::sde::dbuff::BINDING_BYTES, crate::tests::SUPER_WEAPON_CONTENT))).is_err());
}

#[test]
fn retained_policy_rebuild_checks_identity_and_digest() {
    let lua = Lua::new();
    let row = super::super::package_row(NAMESPACE.into(), "1".into(), b"registration".to_vec(), SOURCE.to_vec(), DATA.to_vec()).unwrap();
    let config = LuaConfig::default();
    super::super::verify_row(&row, config.data_file_limit_bytes).unwrap();
    let package = super::super::build_package(&lua, row.clone(), &config, &infinity_sde::testing::empty(crate::sde::dbuff::BINDING_BYTES, crate::tests::SUPER_WEAPON_CONTENT), super::super::daily_goals::model::ValidationContext::Retained, None).unwrap();
    assert!(matches!(package.domain, super::super::PackageDomain::Killmarks(_)));
    let mut changed = (*row).clone();
    changed.data.push(b' ');
    assert!(super::super::verify_row(&changed, config.data_file_limit_bytes).is_err());
    changed = (*row).clone(); changed.identity.compiler_identity = "other".into();
    assert!(super::super::verify_row(&changed, config.data_file_limit_bytes).is_err());
}
