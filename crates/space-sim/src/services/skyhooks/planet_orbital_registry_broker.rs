//! `planetOrbitalRegistryBroker` settings and identity-dependent tax queries.
//! Mirrors `orbitalConfiguration.py` and `importExportUI.py`; settings persist in
//! `game.skyhook_settings`. PI imports and exports are deliberately not implemented.
use crate::client::Client;
use infinity_service::{call::{Call, CallResult}, identity::Identity, values::{keyval, value_field}};
use infinity_storage::dao::skyhooks::SettingsRow;
use marshal::Value;
use super::rpc::{boolean, invalid, optional_id, positive, resources};

/// `orbitalConfiguration.taxRates`, in its original client order.
const TAX_KEYS: [&str; 7] = ["corporation", "alliance", "standingHorrible", "standingBad", "standingNeutral", "standingGood", "standingHigh"];

fn number(value: &Value) -> Result<f64, infinity_service::call::CallError> {
    match value { Value::Float(value) if value.is_finite() => Ok(*value), Value::Int(value) => Ok(*value as f64), _ => Err(invalid()) }
}

pub(super) fn encode(settings: &SettingsRow) -> Value {
    Value::tuple([
        Value::Int(settings.reinforce_hour),
        keyval(TAX_KEYS.into_iter().zip(settings.tax_rates.iter().map(|rate| rate.map_or(Value::None, Value::Float)))),
        Value::Float(settings.standing), Value::Bool(settings.allow_alliance), Value::Bool(settings.allow_standings),
        settings.take_acl.map_or(Value::None, Value::Int),
    ])
}

pub(super) fn decode(args: &[Value]) -> Result<SettingsRow, infinity_service::call::CallError> {
    let [item, Value::Int(hour), taxes, standing, alliance, standings, acl] = args else { return Err(invalid()) };
    let mut tax_rates = [None; TAX_KEYS.len()];
    for (rate, key) in tax_rates.iter_mut().zip(TAX_KEYS) {
        let value = value_field(taxes, key).ok_or_else(invalid)?;
        *rate = match value { Value::None => None, value => Some(number(value)?) };
    }
    Ok(SettingsRow { item_id: positive(item)?, reinforce_hour: *hour, tax_rates, standing: number(standing)?,
        allow_alliance: boolean(alliance)?, allow_standings: boolean(standings)?, take_acl: optional_id(acl)? })
}

pub(super) async fn run(c: &Client, call: &Call<'_>) -> CallResult {
    let identity = Identity::from_session(&c.session);
    match (call.method, call.args) {
        ("GetSettingsInfo", [item]) => super::settings::get(resources(c), identity, positive(item)?).await.map(|settings| encode(&settings)),
        ("GetTaxRate", [item]) => super::settings::tax(resources(c), identity, positive(item)?).await.map(|rate| rate.map_or(Value::None, Value::Float)),
        ("UpdateSettings", args) => {
            let settings = decode(args)?;
            super::settings::update(resources(c), identity, settings.item_id, settings).await?;
            Ok(Value::None)
        }
        _ => Err(invalid()),
    }
}
