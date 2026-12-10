//! Universal name search (`search.Query` and `search.QuickQuery`).
//! Mirrors `eve/client/script/ui/util/searchUtil.py:GetResultsByGroupID` and
//! `GetResultsList`, and the ticker path in `searchOld.py:__Search`.
//! Dynamic names are read live through storage DAO; static English/Chinese names
//! are startup SDE projections. Both RPCs share matching and a 500-result cap:
//! Query caps grouped (type, ID) entries; QuickQuery deduplicates IDs before
//! applying its cap so cross-group memberships cannot displace unique matches.
//! Upwell result types are accepted but unsupported and therefore empty. No
//! inline structure records, remote search backend or name cache is provided.

mod engine;
mod matching;

use crate::client::Client;
use infinity_core::{consts::search, messages};
use infinity_service::call::{Call, CallError, CallResult, notify_error};
use marshal::Value;
use std::borrow::Cow;
use std::collections::BTreeSet;

pub async fn dispatch(c: &mut Client, call: &Call<'_>) -> Option<CallResult> {
    match (call.service, call.method) {
        ("search", "Query" | "QuickQuery") => Some(query(c, call).await),
        _ => None,
    }
}

struct Request<'a> {
    text: Cow<'a, str>,
    groups: Vec<i64>,
    exact: i64,
    hide_npc: bool,
    only_alt_name: bool,
}

fn invalid() -> CallError { notify_error(messages::search::INVALID_ARGUMENTS) }

fn integer(value: &Value) -> Result<i64, CallError> {
    match value { Value::Int(value) => Ok(*value), _ => Err(invalid()) }
}

fn boolean(value: &Value) -> Result<bool, CallError> {
    match value {
        Value::Bool(value) => Ok(*value),
        Value::Int(0) => Ok(false),
        Value::Int(1) => Ok(true),
        _ => Err(invalid()),
    }
}

fn request<'a>(call: &'a Call<'_>) -> Result<Request<'a>, CallError> {
    if call.args.len() < 2 || call.args.len() > 5 { return Err(invalid()); }
    let text = call.args[0].as_text().ok_or_else(invalid)?;
    let group_values = match &call.args[1] {
        Value::List(values) | Value::Tuple(values) => values,
        _ => return Err(invalid()),
    };
    let mut groups = BTreeSet::new();
    for value in group_values {
        let group = integer(value)?;
        if !search::RESULT_TYPES.contains(&group) {
            return Err(notify_error(messages::search::UNKNOWN_GROUP));
        }
        groups.insert(group);
    }
    // searchUtil sends these named arguments. Positional compatibility uses
    // exact, hideNPC, onlyAltName; no retail positional signature is assumed.
    let mut options = [call.args.get(2), call.args.get(3), call.args.get(4)];
    let kwargs = match call.kwargs {
        Value::None => &[][..],
        Value::Dict(pairs) => pairs.as_slice(),
        _ => return Err(invalid()),
    };
    for (key, value) in kwargs {
        let index = match key.as_text().as_deref() {
            Some("exact") => 0,
            Some("hideNPC") => 1,
            Some("onlyAltName") => 2,
            _ => return Err(invalid()),
        };
        if options[index].replace(value).is_some() { return Err(invalid()); }
    }
    let exact = options[0].map(integer).transpose()?.unwrap_or(search::PARTIAL_TERMS);
    let hide_npc = options[1].map(boolean).transpose()?.unwrap_or(false);
    let only_alt_name = options[2].map(boolean).transpose()?.unwrap_or(false);
    if !matches!(exact, search::PARTIAL_TERMS | search::EXACT_TERMS | search::EXACT_PHRASE | search::EXACT_PHRASE_ONLY)
        && !(only_alt_name && exact == search::LEGACY_ALT_NAME) {
        return Err(notify_error(messages::search::INVALID_MODE));
    }
    Ok(Request { text, groups: groups.into_iter().collect(), exact, hide_npc, only_alt_name })
}

/// Parse once at the RPC boundary, then encode the bounded matched result.
pub(super) async fn query(c: &Client, call: &Call<'_>) -> CallResult {
    let request = request(call)?;
    let quick = call.method == "QuickQuery";
    let results = engine::query(&c.db, &c.sde, &request.text, &request.groups,
        request.exact, request.hide_npc, request.only_alt_name, quick).await?;
    if quick {
        return Ok(Value::List(results.into_iter().map(|(_, id)| Value::Int(id)).collect()));
    }
    let mut grouped = Vec::new();
    for (group, id) in results {
        match grouped.last_mut() {
            Some((Value::Int(last), Value::List(ids))) if *last == group => ids.push(Value::Int(id)),
            _ => grouped.push((Value::Int(group), Value::List(vec![Value::Int(id)]))),
        }
    }
    Ok(Value::Dict(grouped))
}

#[cfg(all(test, feature = "tests-services"))]
mod tests;
