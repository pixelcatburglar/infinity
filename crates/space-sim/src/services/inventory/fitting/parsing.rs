//! Strict FitFitting argument decoding.
//! Mirrors `fittingSvc.py:618` (seven positional args) and
//! `shipfitting/fitting.py:119` (all six KeyVal fields). It refuses malformed
//! arity, non-integers, non-positive quantities, non-fitting or duplicate
//! flags, missing KeyVal fields and abnormal instance state rather than
//! converting invalid inputs into empty demand.
//!
//! Args: `(shipID, shipTypeID, {typeID: set(itemID)}, locationID, KeyVal,
//! cargoItemsByType, fitRigs)`. Candidate item IDs are hints only; ownership,
//! type and location are re-proven before consumption.

use std::collections::{BTreeMap, BTreeSet};

use infinity_core::messages;
use marshal::Value;

use infinity_service::call::{notify_error, Call, CallError};
use infinity_service::inventory::is_fitting_flag;
use super::planning::{self, SlotRequest};

/// Everything the seven FitFitting args decode into.
#[derive(Clone)]
pub(in crate::services) struct ParsedFit {
    pub ship_id: i64,
    pub ship_type_id: i32,
    /// typeID → deduplicated candidate item IDs (ascending order, deterministic).
    pub candidates: BTreeMap<i32, Vec<i64>>,
    pub source_location: i64,
    /// modulesByFlag normalized and sorted into apply order.
    pub modules: Vec<SlotRequest>,
    /// Explicit cargo + charges + ice + implants merged into one cargo target.
    pub cargo: BTreeMap<i32, i64>,
    pub drones: BTreeMap<i32, i64>,
    pub fighters: BTreeMap<i32, i64>,
    pub fit_rigs: bool,
}

fn malformed() -> CallError {
    notify_error(messages::inventory::FIT_REQUEST_INVALID)
}

/// No real call of these two methods carries keyword args; anything else refuses.
pub(super) fn kwargs_empty(v: &Value) -> bool {
    match v {
        Value::None => true,
        Value::Dict(pairs) => pairs.is_empty(),
        _ => false,
    }
}

/// A wire integer: `Value::Int` only. Bools and floats are not coerced.
fn strict_int(v: &Value) -> Result<i64, CallError> {
    match v {
        Value::Int(i) => Ok(*i),
        _ => Err(malformed()),
    }
}

fn strict_type_id(v: &Value) -> Result<i32, CallError> {
    let id = strict_int(v)?;
    i32::try_from(id).ok().filter(|&id| id > 0).ok_or_else(malformed)
}

/// Key/value pairs of a marshalled dict or a KeyVal instance whose state is a
/// dict. Any other shape or state is malformed, never read as empty.
fn dict_pairs(v: &Value) -> Result<&[(Value, Value)], CallError> {
    match v {
        Value::Dict(pairs) => Ok(pairs),
        Value::Instance(_, state) => match state.as_ref() {
            Value::Dict(pairs) => Ok(pairs),
            _ => Err(malformed()),
        },
        _ => Err(malformed()),
    }
}

/// A required field of the KeyVal argument: it must be an Instance with a dict
/// state or a plain dict, and the field must be present. The real client always
/// sends every field; absence is not an empty map.
fn required_field<'a>(v: &'a Value, name: &str) -> Result<&'a Value, CallError> {
    let state = match v {
        Value::Instance(_, state) => state.as_ref(),
        Value::Dict(_) => v,
        _ => return Err(malformed()),
    };
    state.get(name).filter(|f| !f.is_none()).ok_or_else(malformed)
}

/// `{typeID: quantity}` with strict positive-i64 quantities, summed on repeats.
fn quantities_map(v: &Value) -> Result<BTreeMap<i32, i64>, CallError> {
    let mut out = BTreeMap::new();
    for (key, qty) in dict_pairs(v)? {
        let type_id = strict_type_id(key)?;
        let quantity = strict_int(qty)?;
        if quantity <= 0 { return Err(malformed()); }
        let entry = out.entry(type_id).or_insert(0_i64);
        *entry = entry.checked_add(quantity).ok_or_else(malformed)?;
    }
    Ok(out)
}

/// `{typeID: set/list/tuple(itemID)}`; each id deduplicated and positive.
fn candidates_map(v: &Value) -> Result<BTreeMap<i32, Vec<i64>>, CallError> {
    let mut out = BTreeMap::new();
    for (key, ids) in dict_pairs(v)? {
        let type_id = strict_type_id(key)?;
        let items = ids.items().ok_or_else(malformed)?;
        let mut seen = BTreeSet::new();
        let mut list = Vec::new();
        for raw in items {
            let id = strict_int(raw)?;
            if id <= 0 { return Err(malformed()); }
            if seen.insert(id) { list.push(id); }
        }
        list.sort_unstable();
        out.entry(type_id).or_insert_with(Vec::new).extend(list);
    }
    Ok(out)
}

/// A `modulesByFlag` map `{flag: typeID}`; every flag must be a real fitting
/// slot flag (low/mid/high, rig or subsystem) and appear at most once.
fn modules_map(v: &Value) -> Result<Vec<SlotRequest>, CallError> {
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    for (key, ty) in dict_pairs(v)? {
        let flag = i32::try_from(strict_int(key)?).ok().filter(|f| is_fitting_flag(*f)).ok_or_else(malformed)?;
        if !seen.insert(flag) { return Err(malformed()); }
        let type_id = strict_type_id(ty)?;
        out.push(SlotRequest { flag, type_id });
    }
    Ok(out)
}

/// The client literal `True`/`False` (or `1`/`0`) for fitRigs.
fn fit_rigs_flag(v: &Value) -> Result<bool, CallError> {
    match v {
        Value::Bool(b) => Ok(*b),
        Value::Int(0) => Ok(false),
        Value::Int(1) => Ok(true),
        _ => Err(malformed()),
    }
}

/// Decode the seven positional FitFitting args; kwargs are not accepted.
pub(super) fn parse(call: &Call<'_>) -> Result<ParsedFit, CallError> {
    if !kwargs_empty(call.kwargs) { return Err(malformed()); }
    let args = &call.args;
    if args.len() != 7 { return Err(malformed()); }
    let ship_id = strict_int(&args[0])?;
    if ship_id <= 0 { return Err(malformed()); }
    let ship_type_id = i32::try_from(strict_int(&args[1])?).ok().filter(|&t| t > 0).ok_or_else(malformed)?;
    let candidates = candidates_map(&args[2])?;
    let source_location = strict_int(&args[3])?;
    if source_location <= 0 { return Err(malformed()); }
    parse_data(ship_id, ship_type_id, candidates, source_location, &args[4], &args[5], &args[6])
}

/// Shared client KeyVal decoder for saved fitting and station multi-fitting.
pub(in crate::services) fn parse_data(
    ship_id: i64, ship_type_id: i32, candidates: BTreeMap<i32, Vec<i64>>, source_location: i64,
    keyval: &Value, explicit_cargo: &Value, rigs: &Value,
) -> Result<ParsedFit, CallError> {
    // The real client always sends every field; all six must be present and
    // well-formed.
    let mut modules = modules_map(required_field(keyval, "modulesByFlag")?)?;
    planning::apply_order(&mut modules);
    let charges = quantities_map(required_field(keyval, "chargesByType")?)?;
    let drones = quantities_map(required_field(keyval, "dronesByType")?)?;
    let fighters = quantities_map(required_field(keyval, "fightersByTypeID")?)?;
    let ice = quantities_map(required_field(keyval, "iceByType")?)?;
    let implants = quantities_map(required_field(keyval, "implantsByTypeID")?)?;
    let explicit_cargo = quantities_map(explicit_cargo)?;
    let fit_rigs = fit_rigs_flag(rigs)?;
    // Cargo is one combined target: explicit cargo, charges, ice and implants
    // all land in the ordinary hold without autoloading or implanting.
    let mut cargo = explicit_cargo;
    for merged in [charges, ice, implants] {
        for (type_id, qty) in merged {
            let entry = cargo.entry(type_id).or_insert(0_i64);
            *entry = entry.checked_add(qty).ok_or_else(malformed)?;
        }
    }
    Ok(ParsedFit { ship_id, ship_type_id, candidates, source_location, modules, cargo, drones, fighters, fit_rigs })
}
