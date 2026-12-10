//! Concrete economic capabilities backed by the server's existing outbox and inventory authority.
//! Runtime effects retain their mixed entry order; no queue, runner or receipt is duplicated.
use std::{future::Future, sync::Arc};
use infinity_core::isk::IskAmount;
use infinity_economy::market::{DepositReceipt, MarketEffect, MarketEvents, MarketInventory, Runtime};
use infinity_service::call::CallError;
use infinity_storage::{Executor, dao::items::loading::Item};
use infinity_sde::Sde;
use tracing::info;
use crate::{db::outbox::{Effect, Outbox, SourceKey}, lua::events::GameEvent, services::{items, inventory::destination::Destination}, space::World};

crate::progress::leaf_effect!(MarketEffect);

impl<E: Send> MarketEvents for Outbox<E> {
    fn market_order_placed(&mut self, char_id: i64, order_id: i64, type_id: i32, quantity: i64, price: IskAmount, is_buy: bool) {
        self.event_from(SourceKey::new("MarketOrderPlaced", order_id), GameEvent::MarketOrderPlaced { char_id, order_id, type_id, quantity, price, is_buy });
    }
    fn market_order_filled(&mut self, order_id: i64, buyer_id: i64, seller_id: i64, type_id: i32, quantity: i64, price: IskAmount, details: infinity_service::facts::MarketFillDetails) {
        self.event_from(SourceKey::new("MarketOrderFilled", details.fill_id), GameEvent::MarketOrderFilled { order_id, buyer_id, seller_id, type_id, quantity, price, details: Some(details) });
    }
}

impl DepositReceipt for items::DepositReceipt {
    fn items(&self) -> impl Iterator<Item = &Item> + Send { self.rows().map(|row| &row.item) }
}

impl<E: Send> MarketInventory for Outbox<E> {
    type Receipt = items::DepositReceipt;
    fn take_items(&mut self, ex: &(impl Executor + ?Sized), item: Item, quantity: i64) -> impl Future<Output = Result<(), CallError>> + Send {
        items::take_items(ex, self, item, quantity)
    }
    fn deposit(&mut self, ex: &(impl Executor + ?Sized), sde: &Arc<Sde>, personal: bool, owner: i64, location: i64, flag: i32, type_id: i32, quantity: i64, binding_owner: Option<i64>) -> impl Future<Output = Result<Self::Receipt, CallError>> + Send {
        async move {
            if personal {
                items::deliver(ex, sde, self, owner, location, type_id, quantity, binding_owner).await
            } else {
                items::deposit(ex, sde, self, &Destination::owned(owner, location, flag), type_id, quantity, 0, binding_owner).await
            }
        }
    }
}

impl Runtime for World {
    type Outbox = Outbox<MarketEffect>;
    fn dispatch<T>(&self, value: T, outbox: Self::Outbox) -> Result<T, CallError> {
        dispatch_market(value, outbox, self)
    }
}

fn dispatch_market<T>(value: T, outbox: Outbox<MarketEffect>, world: &World) -> Result<T, CallError> {
    for effect in outbox.into_entries() {
        match effect {
            Effect::Notification(notification) => notification.dispatch(world, None)?,
            Effect::Operation(MarketEffect::Bought { buyer, quantity, type_id, station, value, order }) =>
                info!(target: "infinity_server::services::market", "market: {buyer} bought {quantity} x {type_id} at {station} for {value} ISK (order {order})"),
            Effect::Operation(MarketEffect::Sold { seller, quantity, type_id, station, value, order }) =>
                info!(target: "infinity_server::services::market", "market: {seller} sold {quantity} x {type_id} at {station} for {value} ISK (order {order})"),
            Effect::Operation(MarketEffect::Placed { buyer, owner, order, quantity, type_id, price }) => {
                let side = if buyer { "buy" } else { "sell" };
                info!(target: "infinity_server::services::market", "market: {owner} placed {side} order {order} for {quantity} x {type_id} at {price} ISK");
            }
            Effect::Operation(MarketEffect::Repriced { owner, order, price }) => info!(target: "infinity_server::services::market", "market: {owner} repriced order {order} to {price} ISK"),
            Effect::Operation(MarketEffect::Cancelled { owner, order }) => info!(target: "infinity_server::services::market", "market: {owner} cancelled order {order}"),
            Effect::Operation(MarketEffect::Expired { owner, order }) => info!(target: "infinity_server::services::market", "market: order {order} of {owner:?} expired"),
        }
    }
    Ok(value)
}

impl<E: Send> infinity_economy::bounty::reward_tax::LoyaltyRewards for Outbox<E> {
    type Mutation = infinity_social::standings::LoyaltyMutation;

    fn add_lp(&mut self, ex: &(impl Executor + ?Sized), recipient: i64, issuer: i64, amount: i64, mutation: Self::Mutation) -> impl Future<Output = Result<(), CallError>> + Send {
        infinity_social::standings::add_lp(ex, self, recipient, issuer, amount, mutation)
    }

    fn change_lp(&mut self, ex: &(impl Executor + ?Sized), owner: i64, issuer: i64, amount: i64, corporation: bool, mutation: Self::Mutation) -> impl Future<Output = Result<Option<i64>, CallError>> + Send {
        infinity_social::standings::change_lp(ex, self, owner, issuer, amount, corporation, mutation)
    }
}

impl<E: Send> infinity_social::standings::LoyaltyEvents for Outbox<E> {
    fn loyalty_points_earned(&mut self, char_id: i64, issuer_id: i64, amount: i64, reason: infinity_service::facts::LoyaltyReason, occurred_at: i64, context: infinity_service::facts::FactContext) {
        self.event(GameEvent::LoyaltyPointsEarned { char_id, issuer_id, amount, reason, occurred_at, context });
    }
}
