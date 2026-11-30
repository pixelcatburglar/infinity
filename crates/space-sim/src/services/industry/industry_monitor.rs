//! `industryMonitor` dispatch for the client industry package, using authorized materials.
//! `ConnectJob` available quantities are projected to the client display limit;
//! stored stack quantities stay exact.
use super::*;

pub(super) async fn dispatch(c: &mut Client, call: &Call<'_>) -> Option<CallResult> {
    let me = c.session.int("charid").unwrap_or(0);
    Some(match (call.service, call.method) {
        // ConnectJob(job.dump()) -> (monitorID, {typeID: quantity available})
        ("industryMonitor", "ConnectJob") => {
            let request = call.args.first().unwrap_or(&Value::None);
            infinity_economy::industry::monitor::connect_job(&c.db, &c.sde, me, request).await
        }
        ("industryMonitor", "DisconnectJob") => Ok(Value::None),

        _ => return None,
    })
}
