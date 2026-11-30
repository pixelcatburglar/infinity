//! Corporation registry input parsing and founding snapshot validation.
//! Mirrors the corporation creation form and wallet selector using current authority and
//! docked-session facts; transport session application remains upper.
use super::*;
use infinity_core::{session::Session, consts::{ORG_NAME_MIN_LENGTH, ORG_NAME_MAX_LENGTH, ORG_SHORT_NAME_MIN_LENGTH, ORG_SHORT_NAME_MAX_LENGTH}};
use infinity_service::call::trimmed_arg_text;
use crate::corps::profile;

pub fn found(call: &Call<'_>) -> Result<FoundInput, CallError> {
    if call.args.len() != 15 {
        return Err(notify_error(messages::corporations::INVALID_CORPORATION_ARGUMENTS));
    }
    let rate = |value: Option<&Value>| {
        let value = value.and_then(Value::as_float).filter(|value| value.is_finite())
            .ok_or_else(|| notify_error(messages::corporations::INVALID_CORPORATION_ARGUMENTS))?;
        Ok::<f64, CallError>(value.clamp(0.0, 1.0))
    };
    Ok(FoundInput {
        name: trimmed_arg_text(call, 0),
        ticker: trimmed_arg_text(call, 1).to_uppercase(),
        description: trimmed_arg_text(call, 2),
        url: trimmed_arg_text(call, 3),
        tax: rate(call.args.get(4))?,
        lp_tax: rate(call.args.get(14))?,
        recruiting: match call.args.get(12) {
            Some(Value::Bool(value)) => *value,
            value => value.and_then(Value::as_int).unwrap_or(1) != 0,
        },
        friendly: matches!(call.args.get(13), Some(Value::Bool(true))),
        shapes: profile::logo(call.args.get(5..12).ok_or_else(|| notify_error(messages::DIRECTOR_REQUIRED_TO_EDIT_CORP_INFO))?)?,
    })
}

pub async fn founding_snapshot(db: &(impl Executor + ?Sized), session: &Session, me: i64, input: &FoundInput) -> Result<(i64, i64), CallError> {
    let Some(station) = session.int("stationid") else {
        return Err(notify_error(messages::STATION_DOCK_REQUIRED_TO_CREATE_CORP));
    };
    if !(ORG_NAME_MIN_LENGTH..=ORG_NAME_MAX_LENGTH).contains(&input.name.chars().count()) {
        return Err(notify_error(messages::CORP_NAME_LENGTH_INVALID));
    }
    if !(ORG_SHORT_NAME_MIN_LENGTH..=ORG_SHORT_NAME_MAX_LENGTH).contains(&input.ticker.chars().count()) || !input.ticker.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-') {
        return Err(notify_error(messages::CORP_SHORT_NAME_INVALID));
    }
    let (current, _) = membership(db, me).await?;
    Ok((station, current))
}

pub async fn account_key(db: &(impl Executor + ?Sized), session: &Session, call: &Call<'_>) -> Result<i32, CallError> {
    let invalid = || notify_error(messages::DEPARTMENT_WALLET_WITHDRAW_UNAUTHORIZED);
    let key = match call.args { [Value::Int(key)] => i32::try_from(*key).ok().filter(|key| infinity_economy::corpwallet::valid_key(*key)), _ => None };
    let key = key.ok_or_else(invalid)?;
    let me = session.int("charid").unwrap_or(0);
    let corp = session.int("corpid").unwrap_or(0);
    if !infinity_economy::corpwallet::may_take(db, me, corp, key).await? { return Err(invalid()); }
    Ok(key)
}
