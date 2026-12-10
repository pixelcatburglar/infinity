//! Strict FitFitting argument decoding: real wire shapes only, malformed input
//! refuses instead of coercing to an empty demand. Pure function, no database.

use crate::services::inventory::fitting::parsing::{self, ParsedFit};
use crate::services::inventory::inv_inventory::tests::fit_keyval;
use infinity_service::call::{Call, CallError};
use infinity_core::consts::{FLAG_FITTING_FIRST, FLAG_RIG_FIRST};
use marshal::Value;

fn parse_args(args: &[Value]) -> Result<ParsedFit, CallError> {
    let kwargs = Value::Dict(vec![]);
    parsing::parse(&Call { request: None, service: crate::services::inventory::INVENTORY, method: "FitFitting", args, kwargs: &kwargs, bound: true, bind_params: None })
}

fn fit_call(ship: i64, ship_type: i64, items: Value, location: i64, kv: Value, cargo: Value, rigs: Value) -> Vec<Value> {
    vec![Value::Int(ship), Value::Int(ship_type), items, Value::Int(location), kv, cargo, rigs]
}

fn empty() -> Value { Value::Dict(vec![]) }

#[test]
fn parses_all_seven_args_and_merges_cargo_targets() {
    // A real call: deduplicated candidates (a python set decodes too), all six
    // KeyVal fields, cargo merged across four legs, rigs flagged.
    let items = Value::Dict(vec![
        (Value::Int(100), Value::List(vec![Value::Int(11), Value::Int(12), Value::Int(11)])),
        (Value::Int(200), Value::reduce("__builtin__.set", vec![Value::List(vec![Value::Int(7)])], None)),
    ]);
    let kv = fit_keyval(
        Value::Dict(vec![
            (Value::Int(i64::from(FLAG_FITTING_FIRST)), Value::Int(100)),
            (Value::Int(i64::from(FLAG_RIG_FIRST)), Value::Int(100)),
        ]),
        Value::Dict(vec![(Value::Int(200), Value::Int(40))]),
        Value::Dict(vec![(Value::Int(300), Value::Int(5))]),
        Value::Dict(vec![(Value::Int(400), Value::Int(2))]),
        Value::Dict(vec![(Value::Int(200), Value::Int(10))]),
        Value::Dict(vec![(Value::Int(500), Value::Int(1))]),
    );
    let args = fit_call(9, 42, items, 7, kv, Value::Dict(vec![(Value::Int(200), Value::Int(50))]), Value::Bool(true));
    let parsed = parse_args(&args).expect("valid call");
    assert_eq!((parsed.ship_id, parsed.ship_type_id, parsed.source_location, parsed.fit_rigs), (9, 42, 7, true));
    // Duplicate item IDs are deduplicated and sorted; the set decodes.
    assert_eq!(parsed.candidates[&100], vec![11, 12]);
    assert_eq!(parsed.candidates[&200], vec![7]);
    // Apply order: subsystems first, rigs, then everything else by flag;
    // a rig demand sorts ahead of the ordinary slot here.
    assert_eq!(parsed.modules.iter().map(|s| s.flag).collect::<Vec<_>>(),
        vec![FLAG_RIG_FIRST, FLAG_FITTING_FIRST]);
    // Explicit cargo, charges, ice and implants merge into one cargo target.
    assert_eq!(parsed.cargo, [(200, 100), (500, 1)].into_iter().collect::<std::collections::BTreeMap<_, _>>());
    assert_eq!(parsed.drones, [(300, 5)].into_iter().collect::<std::collections::BTreeMap<_, _>>());
    assert_eq!(parsed.fighters, [(400, 2)].into_iter().collect::<std::collections::BTreeMap<_, _>>());
}

/// A missing field must not turn an incomplete fitting into an empty demand.
#[test]
fn malformed_inputs_refuse_instead_of_coercing() {
    let kv = Value::instance("utillib.KeyVal", vec![("modulesByFlag", empty())]);
    let args = fit_call(9, 42, empty(), 7, kv, empty(), Value::Bool(true));
    assert!(matches!(parse_args(&args), Err(CallError::User { .. })),
        "an incomplete fitting must not become an empty request");
}
