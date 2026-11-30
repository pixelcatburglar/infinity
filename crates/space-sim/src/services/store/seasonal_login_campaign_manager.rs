//! seasonalLoginCampaignManager for loginrewards/client/seasonalLoginCampaignService.py.
//! Uses SDE campaign data and game reward claims; only the newest campaign is supported.
use infinity_core::time::{filetime_now};
use super::*;
use crate::{db::{Db, outbox::{dispatch_world, Outbox}}, space::{NotifyTx, World}};
use infinity_sde::store::Campaign;
use std::sync::Arc;

/// Settle an account's new daily reward and any eligible missed Omega rewards atomically.
async fn claim_reward(db: &Db, world: &World, campaign: &Campaign, user: i64, sender: NotifyTx) -> Result<bool, CallError> {
    let _lock = infinity_economy::market::lock().await;
    let now = filetime_now();
    let data = Arc::new((campaign.id, campaign.alpha.clone(), campaign.omega.clone(), campaign.retro_claim));
    db.transaction(|tx, outbox: &mut Outbox| {
        let data = Arc::clone(&data);
        let sender = sender.clone();
        Box::pin(async move {
            infinity_economy::store::seasonal::claim_in(tx, outbox, &data, user, sender, now).await
        })
    }, |value, outbox| async move { dispatch_world(value, outbox, world) }).await
}

async fn seasonal(c: &mut Client, call: &Call<'_>) -> CallResult {
    if call.method == "claim_reward" {
        let Some(data) = c.sde.store.campaign() else { return Ok(Value::Bool(false)); };
        claim_reward(&c.db, &c.world, data, c.login.user_id, c.notify_tx.clone()).await.map(Value::Bool)
    } else {
        infinity_economy::store::seasonal::read(&c.db, &c.sde, c.login.user_id, call.method).await
    }
}
pub(super) async fn dispatch(c: &mut Client, call: &Call<'_>) -> Option<CallResult> {
    Some(match (call.service, call.method) {
        ("seasonalLoginCampaignManager", _) => seasonal(c, call).await,

        _ => return None,
    })
}


#[cfg(all(test, feature = "tests-economy"))] mod tests;
