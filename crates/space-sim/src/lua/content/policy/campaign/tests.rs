//! Authored placement and timing plans exercised through the production pin.
use super::*;
use std::sync::{Arc, Mutex};
use crate::lua::{Registry, content::{ContentDefinitions, Package, policy::Values}};

fn pin() -> PinnedPolicy {
    let bytes = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/lua/content/sovereignty/data/policy.json")).to_vec();
    let source = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/lua/content/sovereignty/policy.lua")).to_vec();
    let version = serde_json::from_slice::<serde_json::Value>(&bytes).unwrap()["version"].as_str().unwrap().to_owned();
    let package = Arc::new(Package {
        row: crate::lua::content::package_row("sovereignty".into(), version.clone(), Vec::new(), source, bytes.clone()).unwrap(),
        domain: PackageDomain::Sovereignty(Values::parse(&bytes, &version).unwrap()),
        config: Default::default(),
    });
    let registry = Arc::new(Registry { lua: mlua::Lua::new(), overrides: Mutex::new(Default::default()), claims: Default::default(),
        content: ContentDefinitions { packages: [("sovereignty".into(), package)].into_iter().collect() } });
    PinnedPolicy::pin(registry, "sovereignty").unwrap()
}

#[test]
fn authored_campaign_window_replay_and_population_caps() {
    let pin = pin();
    let start = 134_000_000_000_000_000;
    let end = start + infinity_core::consts::FILETIME_HOUR;
    let selected = pin.campaign_start(start, end, 0.25).unwrap();
    assert_eq!(selected, start + (end - start) / 4);
    assert_eq!(pin.campaign_start(start, end, 0.25).unwrap(), selected);
    let policy = pin.campaign().unwrap();
    let candidates = [(41, policy.per_system_limit), (42, 0), (43, 1)];
    assert_eq!(pin.campaign_spawn(&candidates, 6, 0.0, false).unwrap(), Some(42));
    assert_eq!(pin.campaign_spawn(&candidates, 6, 0.75, false).unwrap(), Some(43));
    assert_eq!(pin.campaign_spawn(&candidates, policy.total_limit, 0.0, false).unwrap(), None);
    assert_eq!(pin.campaign_spawn(&candidates, 6, policy.growth_probability, true).unwrap(), None);
    assert_eq!(pin.campaign_spawn(&candidates, 6, 0.0, true).unwrap(), Some(42));
    assert_eq!(pin.campaign_spawn(&[(41, policy.per_system_limit)], 5, 0.0, false).unwrap(), None);
}
