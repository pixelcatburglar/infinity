//! Current-connection AIR tutorial notification adapter.
//! Persistence lives in infinity-social; this adapter preserves the direct-client queue
//! and logs only after the state write and notification have succeeded.
use crate::client::Client;
use infinity_service::call::{Call, CallResult};
use infinity_social::npe::air_npe;
use marshal::Value;
use tracing::info;

pub(super) async fn dispatch(c: &mut Client, call: &Call<'_>) -> Option<CallResult> {
    Some(match (call.service, call.method) {
        ("air_npe", "get_air_npe_state") => {
            let char_id = c.session.int("charid")?;
            air_npe::state_of(&c.db, char_id).await.map(|s| Value::Int(i64::from(s)))
        }
        ("air_npe", "skip_air_npe") => {
            let char_id = c.session.int("charid")?;
            match air_npe::skip(&c.db, char_id).await {
                Ok(state) => {
                    c.notify("OnAirNpeStateChanged", vec![Value::Int(char_id), Value::Int(i64::from(state))]);
                    info!(target: "infinity_server::services::npe::air_npe", user = c.login.user_id, "character {char_id}: AIR NPE state {state}");
                    Ok(Value::None)
                }
                Err(error) => Err(error),
            }
        }
        _ => return None,
    })
}
