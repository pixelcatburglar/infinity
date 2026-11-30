use super::*;
use mlua::Lua;
use infinity_config::lua::LuaConfig;
use infinity_sde::dogma::Dogma;
use infinity_sde::testing::dogma::{fighter_fixture, FighterEffect};
use infinity_sde::testing::types::effect_fixture;
use infinity_sde::Sde;
use std::sync::Arc;

const SOURCE: &[u8] = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/lua/content/fighters/rules.lua"));
const AUTHORED: &[u8] = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/lua/content/fighters/data/policy.json"));
const MESSAGES: &[u8] = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/lua/content/fighters/messages.lua"));

/// A synthetic row in the publisher's original native shape. Identifiers are
/// fixtures, not captured client data.
fn dataset(slot: serde_json::Value, counts: serde_json::Value) -> Vec<u8> {
    serde_json::to_vec(&serde_json::json!({
        "schema": "infinity-content-dataset", "schema_version": 1, "client_build": "test", "source_resource": "test",
        "records": [{ "key": "", "data": {
            "abilities": [
                { "key": 22, "data": { "targetMode": "itemTargeted", "displayNameID": 101, "iconID": 2, "turretGraphicID": 9, "disallowInLowSec": false, "disallowInHighSec": false, "tooltipTextID": 11 } },
                { "key": 7, "data": { "targetMode": "pointTargeted", "displayNameID": 102, "iconID": 3, "disallowInLowSec": true, "disallowInHighSec": true } }
            ],
            "unused_ability_ids": [1],
            "classes": counts,
            "types": [
                { "key": 7, "group": 1652, "class": "LIGHT", "data": { "abilitySlot0": slot } },
                { "key": 8, "group": 4777, "class": "STANDUP_LIGHT", "data": { "abilitySlot0": { "abilityID": 22 } } }
            ]
        }}]
    })).unwrap()
}

fn counts() -> serde_json::Value {
    serde_json::json!({"LIGHT": 1, "SUPPORT": 0, "HEAVY": 0, "STANDUP_LIGHT": 1, "STANDUP_SUPPORT": 0, "STANDUP_HEAVY": 0})
}

/// Synthetic Sde: types from the shared placement fixture, dogma from the
/// synthetic fighter builder.
fn fighter_sde(groups: &[(i32, Option<i32>)], attributes: &[(i32, Vec<(i32, f64)>)], effects: &[(i32, Vec<i32>)], dogma: Dogma) -> Arc<Sde> {
    let mut sde = Arc::try_unwrap(effect_fixture(infinity_sde::testing::empty(crate::sde::dbuff::BINDING_BYTES, crate::tests::SUPER_WEAPON_CONTENT), groups, attributes, effects)).ok().unwrap();
    sde.dogma = dogma;
    Arc::new(sde)
}

fn declared(effect_id: i32, default: Option<f64>) -> Vec<(i32, Option<f64>)> {
    family_operands(effect_id).iter().map(|operand| (operand.attribute, default)).collect()
}

fn compile_source(dataset: &[u8], sde: Option<&Sde>) -> mlua::Result<Definitions> {
    compile(&Lua::new(), SOURCE, AUTHORED, dataset, MESSAGES, &LuaConfig::default(), sde)
}

#[test]
fn native_rows_compile_the_carrier_slot_and_policy() {
    let slot = serde_json::json!({"abilityID": 22, "cooldownSeconds": 60, "charges": {"chargeCount": 18, "rearmTimeSeconds": 4.0}});
    let definitions = compile_source(&dataset(slot, counts()), None).unwrap();
    assert_eq!(definitions.carrier.len(), 1);
    let fighter = &definitions.carrier[0];
    assert_eq!((fighter.type_id, fighter.class_name.as_str()), (7, "LIGHT"));
    let slot = &fighter.slots[0];
    assert_eq!((slot.slot, slot.ability_id, slot.effect_id), (0, 22, 6465));
    assert_eq!(slot.target_mode, "itemTargeted");
    assert_eq!((slot.charges, slot.rearm_seconds, slot.cooldown_seconds), (Some(18), Some(4.0), Some(60.0)));
    assert_eq!((slot.disallow_high_sec, slot.disallow_low_sec, slot.allow_in_force_field), (false, false, None));
    assert_eq!(slot.turret_graphic_id, Some(9));
    assert_eq!(definitions.class_counts, vec![("HEAVY".into(), 0), ("LIGHT".into(), 1), ("STANDUP_HEAVY".into(), 0), ("STANDUP_LIGHT".into(), 1), ("STANDUP_SUPPORT".into(), 0), ("SUPPORT".into(), 0)]);
    assert!(definitions.shield_only && !definitions.subhit_spill && !definitions.space_rearm && !definitions.service_cost);
    assert!(definitions.tube_repairs_survivors_only && definitions.cooldown_from_first_success && definitions.scoop_after_control_loss_only);
    assert!(definitions.messages.contains_key("unsupported_class") && definitions.aoe_applications == 1);
    let bare = compile_source(&dataset(serde_json::json!({"abilityID": 22}), counts()), None).unwrap();
    assert_eq!((bare.carrier[0].slots[0].charges, bare.carrier[0].slots[0].rearm_seconds), (None, None));
}

#[test]
fn malformed_or_unpublished_operands_are_rejected() {
    for slot in [
        serde_json::json!({"abilityID": 22, "cooldownSeconds": -1}),
        serde_json::json!({"abilityID": 22, "cooldownSeconds": "60"}),
        serde_json::json!({"abilityID": 22, "charges": {"chargeCount": 0, "rearmTimeSeconds": 1.0}}),
        serde_json::json!({"abilityID": 22, "charges": {"chargeCount": 1}}),
        serde_json::json!({"abilityID": 22, "charges": {"chargeCount": -1, "rearmTimeSeconds": 1.0}}),
        serde_json::json!({"abilityID": 0}),
        serde_json::json!({"abilityID": 99}),
        serde_json::json!(5),
    ] {
        assert!(compile_source(&dataset(slot, counts()), None).is_err());
    }
    let mut value: serde_json::Value = serde_json::from_slice(&dataset(serde_json::json!({"abilityID": 22}), counts())).unwrap();
    value["records"][0]["data"]["abilities"].as_array_mut().unwrap().retain(|row| row["key"] != 22);
    assert!(compile_source(&serde_json::to_vec(&value).unwrap(), None).is_err());
    let wrong = serde_json::json!({"LIGHT": 2, "SUPPORT": 0, "HEAVY": 0, "STANDUP_LIGHT": 1, "STANDUP_SUPPORT": 0, "STANDUP_HEAVY": 0});
    assert!(compile_source(&dataset(serde_json::json!({"abilityID": 22}), wrong), None).is_err());
}

#[test]
fn closure_resolves_family_operands_and_pointer_sentinels() {
    let attack = FighterEffect { effect_id: EFFECT_EXCLUDED_6465, duration: Some(2233), range: Some(2236), falloff: Some(2237), resistance: None, modifiers: Vec::new() };
    let sde = fighter_sde(&[(7, Some(1652))], &[(7, Vec::new())], &[], fighter_fixture(&declared(EFFECT_EXCLUDED_6465, Some(0.0)), &[attack]));
    let (operands, skills) = closure(&sde.dogma, &sde.types, 7, EFFECT_EXCLUDED_6465).unwrap();
    assert_eq!(operands, vec![2226, 2227, 2228, 2229, 2230, 2231, 2232, 2233, 2234, 2235, 2236, 2237]);
    assert!(skills.is_empty());
    let missiles = FighterEffect { effect_id: EFFECT_EXCLUDED_6431, duration: Some(2182), range: Some(2149), falloff: None, resistance: None, modifiers: Vec::new() };
    // Zero and absent both mean "unset" for the target-resistance pointer.
    for held in [vec![(2170, 0.0)], Vec::new()] {
        let sde = fighter_sde(&[(7, Some(1652))], &[(7, held)], &[], fighter_fixture(&declared(EFFECT_EXCLUDED_6431, Some(0.0)), &[missiles.clone()]));
        assert!(closure(&sde.dogma, &sde.types, 7, EFFECT_EXCLUDED_6431).unwrap().0.contains(&2170));
    }
    assert_eq!(pointer(f64::from(i32::MAX), 2170).unwrap(), Some(i32::MAX));
    assert_eq!(pointer(0.0, 2170).unwrap(), None);
}

#[test]
fn closure_rejects_malformed_or_missing_operands() {
    let missiles = FighterEffect { effect_id: EFFECT_EXCLUDED_6431, duration: Some(2182), range: Some(2149), falloff: None, resistance: None, modifiers: Vec::new() };
    for value in [9999.0, 1.5, f64::NAN, -1.0, f64::INFINITY, f64::from(i32::MAX) + 1.0] {
        let sde = fighter_sde(&[(7, Some(1652))], &[(7, vec![(2170, value)])], &[], fighter_fixture(&declared(EFFECT_EXCLUDED_6431, Some(0.0)), &[missiles.clone()]));
        assert!(closure(&sde.dogma, &sde.types, 7, EFFECT_EXCLUDED_6431).is_err(), "{value}");
    }
    // A value operand with neither a type value nor a dogma default is missing.
    let attack = FighterEffect { effect_id: EFFECT_EXCLUDED_6465, duration: Some(2233), range: None, falloff: None, resistance: None, modifiers: Vec::new() };
    let sde = fighter_sde(&[(7, Some(1652))], &[(7, Vec::new())], &[], fighter_fixture(&declared(EFFECT_EXCLUDED_6465, None), &[attack]));
    assert!(closure(&sde.dogma, &sde.types, 7, EFFECT_EXCLUDED_6465).is_err());
}

#[test]
fn bomb_requires_a_real_launch_profile_type() {
    let bomb = FighterEffect { effect_id: EFFECT_EXCLUDED_6485, duration: None, range: None, falloff: None, resistance: None, modifiers: Vec::new() };
    let dogma = || fighter_fixture(&declared(EFFECT_EXCLUDED_6485, Some(0.0)), &[bomb.clone()]);
    let sde = fighter_sde(&[(7, Some(1652)), (500, Some(90))], &[(7, vec![(2324, 500.0)])], &[(500, vec![EFFECT_BOMB_LAUNCHING])], dogma());
    assert!(closure(&sde.dogma, &sde.types, 7, EFFECT_EXCLUDED_6485).is_ok());
    let sde = fighter_sde(&[(7, Some(1652)), (500, Some(90))], &[(7, vec![(2324, 500.0)])], &[], dogma());
    assert!(closure(&sde.dogma, &sde.types, 7, EFFECT_EXCLUDED_6485).is_err());
    let sde = fighter_sde(&[(7, Some(1652))], &[(7, Vec::new())], &[], dogma());
    assert!(closure(&sde.dogma, &sde.types, 7, EFFECT_EXCLUDED_6485).is_err());
}

#[test]
fn validate_rejects_retained_operand_and_class_drift() {
    let attack = FighterEffect { effect_id: EFFECT_EXCLUDED_6465, duration: Some(2233), range: Some(2236), falloff: Some(2237), resistance: None, modifiers: Vec::new() };
    let sde = fighter_sde(&[(7, Some(1652)), (8, Some(4777))], &[(7, Vec::new())], &[], fighter_fixture(&declared(EFFECT_EXCLUDED_6465, Some(0.0)), &[attack]));
    let compiled = compile_source(&dataset(serde_json::json!({"abilityID": 22}), counts()), Some(&sde)).unwrap();
    assert!(validate(&compiled, &sde).is_ok());
    let mut drifted = compiled.clone();
    drifted.carrier[0].slots[0].operand_attribute_ids.clear();
    assert!(validate(&drifted, &sde).is_err());
    let mut wrong_class = compiled.clone();
    wrong_class.carrier[0].class_name = "HEAVY".into();
    assert!(validate(&wrong_class, &sde).is_err());
}

#[test]
fn retained_rebuild_rejects_a_changed_snapshot() {
    let data = dataset(serde_json::json!({"abilityID": 22, "cooldownSeconds": 30.0}), counts());
    let attack = FighterEffect { effect_id: EFFECT_EXCLUDED_6465, duration: Some(2233), range: Some(2236), falloff: Some(2237), resistance: None, modifiers: Vec::new() };
    let sde = fighter_sde(&[(7, Some(1652)), (8, Some(4777))], &[(7, Vec::new())], &[], fighter_fixture(&declared(EFFECT_EXCLUDED_6465, Some(0.0)), &[attack]));
    let compiled = compile_source(&data, Some(&sde)).unwrap();
    assert!(!compiled.carrier[0].slots[0].operand_attribute_ids.is_empty());
    let stored = retained_data(AUTHORED, &data, MESSAGES, &compiled).unwrap();
    let version = format!("{}/{}", compiled.version, infinity_core::hash::sha256_hex(&data));
    assert_eq!(rebuild(&Lua::new(), SOURCE, &stored, &version, &LuaConfig::default(), None).unwrap(), compiled);
    let mut tampered: serde_json::Value = serde_json::from_slice(&stored).unwrap();
    tampered["compiled"]["cooldown_from_first_success"] = serde_json::json!(false);
    assert!(rebuild(&Lua::new(), SOURCE, &serde_json::to_vec(&tampered).unwrap(), &version, &LuaConfig::default(), None).is_err());
}
