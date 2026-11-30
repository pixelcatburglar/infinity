//! Home station lookup for the client's home_station service and body transitions.
//! Reads home IDs from game characters and resolves required location fields
//! from the startup SDE. Live clone self-destruction stays in the host.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Station {
    pub station_id: i64,
    pub solar_system_id: i64,
    pub constellation_id: i64,
    pub region_id: i64,
}

/// Resolve a station row with the required location fields; a missing row or a
/// null required field is a data fault, never a fallback.
pub fn resolve(sde: &infinity_sde::Sde, id: i64) -> Result<Station, CallError> {
    let station = sde.map.station(id)
        .ok_or_else(|| CallError::Internal(anyhow::anyhow!("home station required row not found")))?;
    let required = |value: Option<i64>| value.ok_or_else(|| CallError::Internal(anyhow::anyhow!("home station required field is null")));
    Ok(Station {
        station_id: station.station_id,
        solar_system_id: required(station.solar_system_id)?,
        constellation_id: required(station.constellation_id)?,
        region_id: required(station.region_id)?,
    })
}

/// The character's ordinary home: the explicit home station, else the current station.
pub async fn home(ex: &(impl infinity_storage::Executor + ?Sized), sde: &infinity_sde::Sde, me: i64) -> Result<Station, CallError> {
    let id = infinity_storage::dao::characters::ship::home_station(ex, me).await.map_err(db_err)?
        .ok_or_else(|| CallError::Internal(anyhow::anyhow!("home station required row not found")))?;
    resolve(sde, id)
}

pub(super) async fn dispatch<C: TransactionContext<R::Outbox>, R: CharacterRuntime>(c: &Context<'_, C, R>, call: &Call<'_>) -> Option<CallResult> {
    let me = char_id(c);
    Some(match (call.service, call.method) {
        ("home_station", "get_home_station") => {
            async {
                let id = infinity_storage::dao::characters::social::home_station_id(c.db, me).await.map_err(db_err)?;
                let Some(r) = id.and_then(|id| c.sde.map.station(id)) else { return Ok(Value::None) };
                let type_id = r.type_id.ok_or_else(|| CallError::Internal(anyhow::anyhow!("home station type_id is null")))?;
                let solar_system_id = r.solar_system_id.ok_or_else(|| CallError::Internal(anyhow::anyhow!("home station solar_system_id is null")))?;
                Ok(keyval([
                    ("id", Value::Int(r.station_id)),
                    ("type_id", Value::Int(type_id)),
                    ("solar_system_id", Value::Int(solar_system_id)),
                    ("is_fallback", Value::Bool(false)),
                ]))
            }.await
        }
        _ => return None,
    })
}

