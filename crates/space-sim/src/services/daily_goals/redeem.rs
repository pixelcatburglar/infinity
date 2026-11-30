//! Atomic settlement of frozen daily rewards through the shared economy authorities.
//! The daily-goal client redeems completed rights into character balances and hangars.
//! Receipts and effects use the daily-goal tables and the account PLEX vault.
//! Expired completed rights remain redeemable; redemption tokens are not used.
use std::sync::Arc;
use infinity_core::consts::IX_LOCATION_ID;
use infinity_storage::{Executor, dao::daily_goals::{instances, rewards}};
use crate::{db::outbox::{self, Outbox}, gateway::notices::GatewayNotice, services::inventory::notifications::route_target};
use infinity_social::daily_goals::redeem::{self as business, Outcome};
use infinity_service::{identity::Identity, items::notify_item_change};
use marshal::Value;
use super::{facts, queries, wire, Error, Resources};

/// Settle all currently eligible unclaimed assets in a single transaction.
pub(crate) async fn redeem(resources: &Resources, identity: &Identity, user: i64, id: &str, current_location: bool, at: i64) -> Result<(), Error> {
    let character = identity.char_id;
    let id = id.to_owned();
    loop {
        let prepared = queries::read_one(resources, user, character, &id, at).await?;
        let (grade_revision, location) = business::capture(&resources.db, &prepared, user, character, &id).await?;
        let notice = wire::redeemed_notice(character, &id)?;
        let target = u32::try_from(character).map_err(|_| Error::Invalid)?;
        let prepared = Arc::new(prepared);
        let sde = Arc::clone(&resources.sde);
        let _market = infinity_economy::market::lock().await;
        let result = resources.db.transaction::<_, _, Error, Outbox, _, _, _>(|tx, outbox| {
            let notice = notice.retarget(infinity_wire::protocol::target_group::Target::Character(target)).map_err(|e| Error::from(crate::gateway::notices::producer_error(e)));
            let prepared = Arc::clone(&prepared);
            let id = id.clone();
            let sde = Arc::clone(&sde);
            Box::pin(async move {
                business::settle(tx, outbox, &sde, &prepared.view, user, character, &id, grade_revision, location, current_location, at, notice).await
            })
        }, |value, outbox| std::future::ready(outbox::dispatch_world(value, outbox, &resources.world).map_err(Error::from))).await?;
        match result { Outcome::Done => return Ok(()), Outcome::Stale => continue }
    }
}

impl business::Effects for Outbox {
    type Notice = GatewayNotice;
    fn redeemed(&mut self, notice: GatewayNotice) { self.notify_gateway(notice); }
    async fn item_changed(&mut self, tx: &(impl Executor + ?Sized), sde: &infinity_sde::Sde, item_id: i64, character: i64) -> Result<(), Error> {
        let mut child = Outbox::default();
        notify_item_change(tx, sde, &mut child, item_id, vec![(IX_LOCATION_ID, Value::Int(0))]).await?;
        self.append_routed(child, |n| route_target(n, character, None));
        Ok(())
    }
    fn evermarks(&mut self, goal: &instances::GoalRow, asset: &rewards::RewardRow, at: i64) -> Result<(), Error> { facts::evermarks(self, goal, asset, at) }
}

#[cfg(all(test, feature = "tests-content"))] mod tests;
