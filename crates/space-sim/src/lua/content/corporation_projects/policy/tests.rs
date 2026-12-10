//! Shipped pure policy consumer: exact matching and calendar expiry boundaries.
use super::*;
use crate::lua::content::corporation_projects::model::{Filter, Method};
use std::collections::BTreeMap;
#[test]
fn shipped_policy_keeps_exact_filters_caps_and_calendar_year() {
    let lua = Lua::new();
    let config = LuaConfig::default();
    let source = include_bytes!("../../../../../lua/content/corporation_projects/policy.lua");
    let data = include_bytes!("../../../../../lua/content/corporation_projects/policy.json");
    let definitions = super::super::compile(&lua, source, data, "1", &config).unwrap();
    let configuration = MethodConfig { method: Method::DamageShip, wire_field: "damaged_ship".into(), predicate: Predicate::Equal(Filter::Character, 9_007_199_254_740_993), include_implants: false, wire: Vec::new() };
    let mut input = input(&definitions, &configuration).unwrap();
    input.cap = Some(u64::MAX);
    // 2024-02-29 UTC; the anniversary is 2025-02-28, not March 1.
    input.now = Some(Timestamp { seconds: 1_709_164_800, nanos: 1 });
    input.deadline = Some(Timestamp { seconds: 1_740_787_199, nanos: 999_999_999 });
    let Value::Table(plan) = run(&lua, source, &config, Some("Create"), Some(input.clone())).unwrap() else { panic!("plan") };
    assert!(plan.get::<bool>("valid").unwrap());
    assert_eq!(plan.get::<String>("cap").unwrap(), u64::MAX.to_string());
    input.deadline = Some(Timestamp { seconds: 1_740_787_200, nanos: 0 });
    let Value::Table(plan) = run(&lua, source, &config, Some("Create"), Some(input.clone())).unwrap() else { panic!("plan") };
    assert!(!plan.get::<bool>("valid").unwrap());
    input.predicate = Some(configuration.predicate);
    input.fact = Some(Fact { method: Method::DamageShip, fields: BTreeMap::from([(Filter::Character, vec![9_007_199_254_740_992])]) });
    let Value::Table(plan) = run(&lua, source, &config, Some("Match"), Some(input.clone())).unwrap() else { panic!("plan") };
    assert!(!plan.get::<bool>("matched").unwrap());
    input.fact.as_mut().unwrap().fields.insert(Filter::Character, vec![9_007_199_254_740_993]);
    let Value::Table(plan) = run(&lua, source, &config, Some("Match"), Some(input)).unwrap() else { panic!("plan") };
    assert!(plan.get::<bool>("matched").unwrap());
}
