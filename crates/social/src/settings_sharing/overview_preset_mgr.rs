//! Permanent forwardable overview profiles for `overviewPresetMgr`.
//! `eve/client/script/parklife/overview/presetservice.py:GetOverviewDataForSave`
//! supplies dictionaries; `LoadSharedOverviewProfile` consumes top-level pair-list
//! YAML text. Snapshots use `game.shared_setting_links` with the overview namespace.
//! Private links, mutation, expiry and revocation are not supported.
use marshal::Value;
use infinity_core::messages::settings_sharing as messages;
use infinity_service::{call::{Call, CallResult, notify_error}, values::keyval};
use infinity_storage::{Executor, dao::shared_settings::{self, LinkKey, NewLink, Namespace}};
use super::{codec, invalid, sequence};

/// `overviewPresetUtil.py:GetDictFromList` unpacks exactly two values per entry.
const PAIR_ARITY: usize = 2;

fn pairs(value: &Value) -> bool {
    sequence(value).is_some_and(|entries| entries.iter().all(|entry| sequence(entry).is_some_and(|pair| pair.len() == PAIR_ARITY)))
}

fn valid_shape(value: &Value) -> bool {
    let Some(presets) = value.get("presets").and_then(sequence) else { return false };
    // Only presets are required by LoadOverviewProfileFromDict. General settings
    // and tabSetup use defaults; unknown fields survive for newer client versions.
    presets.iter().all(|entry| sequence(entry).is_some_and(|pair| {
        pair.len() == PAIR_ARITY && codec::text(&pair[0]).is_some() && pairs(&pair[1])
    })) && value.get("tabSetup").is_none_or(|tabs| {
        sequence(tabs).is_some_and(|entries| entries.iter().all(|entry| sequence(entry).is_some_and(|pair| {
            pair.len() == PAIR_ARITY && matches!(pair[0], Value::Int(_)) && pairs(&pair[1])
        })))
    })
}

pub(super) async fn dispatch(db: &(impl Executor + ?Sized), user_id: i64, call: &Call<'_>) -> Option<CallResult> {
    if !matches!(call.method, "StoreLinkAndGetID" | "GetStoredPreset") { return None; }
    Some(handle(db, user_id, call).await)
}

async fn handle(db: &(impl Executor + ?Sized), user_id: i64, call: &Call<'_>) -> CallResult {
    if user_id <= 0 { return Err(notify_error(messages::AUTH)); }
    if !matches!(call.kwargs, Value::None) && !matches!(call.kwargs, Value::Dict(entries) if entries.is_empty()) { return Err(invalid()); }
    match call.method {
        "StoreLinkAndGetID" => {
            let [value] = call.args else { return Err(invalid()) };
            let policy = &infinity_config::game().shared_settings;
            let (payload, hash) = codec::encode(value, policy.max_payload_bytes, policy.max_nesting_depth).map_err(|_| invalid())?;
            if !valid_shape(value) { return Err(invalid()); }
            let stored = shared_settings::insert(db, &NewLink { namespace: Namespace::Overview, hash_value: &hash, payload: &payload, creator_user_id: user_id }).await?;
            Ok(keyval([("hashvalue", Value::str(hash)), ("sqID", Value::Int(stored.sq_id))]))
        }
        "GetStoredPreset" => {
            let [key] = call.args else { return Err(invalid()) };
            let Some([hash, Value::Int(sq_id)]) = sequence(key) else { return Err(invalid()) };
            let hash = codec::text(hash).ok_or_else(invalid)?;
            let result = shared_settings::get(db, &LinkKey { sq_id: *sq_id, hash_value: hash, namespace: Namespace::Overview }).await?;
            Ok(result.map_or(Value::None, |row| Value::str(row.payload)))
        }
        _ => unreachable!(),
    }
}
