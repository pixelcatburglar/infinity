//! Installed augmentation reads for `skillHandler`, consumed by `godma.py`.
//! Uses `game.items` through the active fit relation and persisted brain metadata.
//! Legacy boosters without timing metadata have no known expiry or duration.
use infinity_service::call::{db_err, CallResult}; use infinity_service::values::keyval;
use infinity_storage::Executor;
use infinity_core::time::filetime_now;
use infinity_core::time::ms_from_filetime_ticks;
use infinity_core::consts::{FLAG_BOOSTER, FLAG_IMPLANT};
use infinity_storage::dao::items::{brain, fit};
use marshal::Value;

pub async fn get_implants(db: &(impl Executor + ?Sized), char_id: i64) -> CallResult {
    let rows = fit::brain_items(db, char_id, filetime_now()).await.map_err(db_err)?;
    Ok(Value::Dict(rows.into_iter().filter(|row| row.flag_id == FLAG_IMPLANT).map(|row| {
        (Value::Int(row.item_id), keyval([
            ("itemID", Value::Int(row.item_id)),
            ("typeID", Value::Int(i64::from(row.type_id))),
        ]))
    }).collect()))
}

pub async fn get_boosters(db: &(impl Executor + ?Sized), char_id: i64) -> CallResult {
    let rows = fit::brain_items(db, char_id, filetime_now()).await.map_err(db_err)?;
    Ok(Value::Dict(rows.into_iter().filter(|row| row.flag_id == FLAG_BOOSTER).map(booster_record).collect()))
}

fn booster_record(row: brain::BrainItem) -> (Value, Value) {
    let duration = row.expires_at.zip(row.activated_at)
        .and_then(|(expiry, activation)| expiry.checked_sub(activation))
        .map(ms_from_filetime_ticks).map(Value::Int).unwrap_or(Value::None);
    let mut effects = row.effect_ids.unwrap_or_default();
    effects.sort_unstable();
    (Value::Int(row.item_id), keyval([
        ("itemID", Value::Int(row.item_id)),
        ("boosterTypeID", Value::Int(i64::from(row.type_id))),
        ("expiryTime", row.expires_at.map(Value::Int).unwrap_or(Value::None)),
        ("boosterDuration", duration),
        ("sideEffectIDs", Value::list(effects.into_iter().map(|id| Value::Int(i64::from(id))))),
    ]))
}

