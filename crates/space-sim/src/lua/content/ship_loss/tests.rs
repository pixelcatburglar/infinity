//! Ship-loss authored policy compilation and safety boundaries.
use super::*;

const SOURCE: &[u8] = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/lua/content/ship_loss/policy.lua"));
const DATA: &[u8] = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/lua/content/ship_loss/data/policy.json"));

#[test]
fn compiled_policy_rejects_changed_drop_deadline_and_priorities() {
    let config = LuaConfig::default();
    let policy = compile(&Lua::new(), SOURCE, DATA, "1", &config, None).unwrap();
    assert_eq!(policy.drop_probability(), 0.5);
    assert_eq!(policy.debris_lifetime_seconds(), 7200);
    let data = std::str::from_utf8(DATA).unwrap();
    for invalid in [data.replace("0.5", "0.25"), data.replace("7200", "3600"),
        data.replace("[\"escape\", \"recovery\"]", "[\"recovery\", \"escape\"]"),
        data.replace("\"void_only\"", "\"pay\""), "{".to_owned()] {
        assert!(compile(&Lua::new(), SOURCE, invalid.as_bytes(), "1", &config, None).is_err());
    }
    assert!(compile(&Lua::new(), SOURCE, DATA, "2", &config, None).is_err());
}
