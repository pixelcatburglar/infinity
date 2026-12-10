//! marketProxy: regional order books (eve/client/script/ui/services/marketsvc.py).
//!
//! The book holds the NPC orders seeded at the starter stations (crates/storage/sql/market_seed.sql, and
//! region-wide buy orders priced at the configured NPC buy ratio) and players' orders. NPC
//! stock and demand are unlimited, so fills never consume NPC orders.
//!
//! A trade happens at the resting order's price and delivers at the seller's station:
//! personal purchases reach the hangar, corporate purchases reach Deliveries. The seller
//! pays sales tax and an order that rests pays the broker's
//! fee, as marketutil computes them (skilllimits, brokerFee), using effective skills and
//! raw NPC station owner corporation and faction standings from game.standings. Faction-war upgrades are
//! unsupported (upgrade level zero); structure markets are unsupported. A sell
//! order holds its items and a buy order its ISK in escrow until it fills, is cancelled or
//! expires; closed orders move to game.market_order_history, and every fill is a row of
//! game.market_transactions (wallet transactions and price history). Ranges in jumps use
//! the startup-loaded SDE map. Fees, tax, duration, history and maintenance cadence are
//! configured market policies. The SQL startup seed is the static-data exception.
//! Order expiry scans run as durable periodic jobs registered through the services scheduler
//! and persisted in game.jobs, not detached maintenance sleeps. Scan errors reach the scheduler.
//! Personal and corporate cash movements and real fill account identities are recorded transactionally.
//! Issuer, financial owner and asset owner are distinct. Corporate orders preserve their
//! original wallet and source custody; same-account matches are skipped, while separate
//! corporate divisions can trade. Corporate fills continue after issuer departure.
//! Market price and escrow calculations remain floating point; wallet postings use checked
//! exact cents. Upwell markets and shared ship bay sources are unsupported.
//! Combined order charges mutate cash once and journal numeric escrow and broker components;
//! their journal captions identify the authorizing actor, while trade entries identify financial owners.
//! Escrow consumption itself does not move cash or produce a wallet journal entry.
//! Committed fills retain exact gross/tax, issuers, financial accounts and book scope in Lua events.
//! Process-wide economy serialization is unchanged; its gate also keeps windowed
//! wait/hold/caller diagnostics, summarized in the server log (see
//! economy_lock).

use infinity_storage::dao::market::orders::{self, Order, Station};
use infinity_storage::dao::market::trading as trading_dao;
use infinity_storage::dao::market::listings::{self, Area};
use infinity_service::values::{crowset, keyval};
use infinity_service::call::{db_err, notify_error, Call, CallError, CallResult};
use infinity_core::time::filetime_day_start;
use infinity_core::time::filetime_now;
use infinity_core::consts::FILETIME_DAY;
use infinity_core::consts::{OWNER_SCC, REF_BROKER_FEE, REF_MARKET_ESCROW, REF_MARKET_TRANSACTION};
use infinity_storage::dao::wallets::{accounts, journal::Entry};
use crate::wallets::{journal, ownership::FinancialOwner, WalletEvents};
use crate::plex_vault::PlexNotices;
use infinity_service::outbox::{Notifications, OperationSink};
use infinity_storage::{Executor, transaction::TransactionContext};
use infinity_core::{messages, session::Session};
use infinity_service::identity::Identity;
use std::future::Future;
use std::sync::Arc;
use marshal::{DbRowDescriptor, DbType, Value};
use std::collections::HashMap;
use std::sync::OnceLock;
use infinity_core::isk::IskAmount;

mod authorization;
mod assets;
mod cache;
mod notifications;
use notifications::tell_owner;

#[derive(Clone, Copy)]
pub(crate) struct TradeParty { pub(crate) issuer: i64, pub(crate) financial: FinancialOwner }

impl TradeParty {
    pub(super) fn from_order(order: &Order) -> Option<Self> {
        order.char_id.map(|issuer| Self { issuer, financial: FinancialOwner {
            id: order.corporation_id.unwrap_or(issuer), wallet_key: order.wallet_key,
        } })
    }
    pub(super) fn same_account(self, other: Self) -> bool {
        self.financial.id == other.financial.id && self.financial.wallet_key == other.financial.wallet_key
    }
}

#[derive(Clone, Copy)]
pub struct BuyRequest {
    pub station_id: i64, pub type_id: i64, pub price: f64, pub quantity: i64,
    pub range: i64, pub min_volume: i64, pub duration: i64,
    pub expected_brokers_fee: Option<f64>,
}
#[derive(Clone, Copy)]
pub struct SellRequest {
    pub item_id: i64, pub station_id: i64, pub type_id: i64, pub price: f64,
    pub quantity: i64, pub duration: i64, pub office_id: Option<i64>,
    pub expected_brokers_fee: Option<f64>,
}
#[derive(Clone, Copy)]
pub struct ModifyRequest {
    pub order_id: i64, pub new_price: f64, pub bid: bool,
    pub station_id: i64, pub system_id: i64, pub old_price: f64,
    pub range: i64, pub remaining: i64, pub issued: i64,
    pub requested_scope: orders::MarketScope,
}
pub mod economy_lock;
mod fees;
pub mod lifecycle;
mod lists;
mod market_proxy;
pub mod trading;

/// walletEntryFormat._FmtWalletEntryManual selects owner1 as the escrow authorizer.
const ESCROW_AUTHORIZER_REFERENCE: i64 = -1;

const RANGE_STATION: i64 = -1;
const RANGE_SOLAR_SYSTEM: i64 = 0;
const RANGE_REGION: i64 = 32767;
/// marketutil.const.MAX_ORDER_PRICE
const MAX_ORDER_PRICE: f64 = 9_223_372_036_854.0;
/// What the client shows for a system it can't route to.
const UNREACHABLE: i64 = 1_000_000;

// marketHistory orderState
const STATE_CLOSED: i32 = 2; // filled or expired
const STATE_CANCELLED: i32 = 3;

pub enum MarketEffect {
    Bought { buyer: i64, quantity: i64, type_id: i32, station: i64, value: f64, order: i64 },
    Sold { seller: i64, quantity: i64, type_id: i32, station: i64, value: f64, order: i64 },
    Placed { buyer: bool, owner: i64, order: i64, quantity: i64, type_id: i32, price: f64 },
    Repriced { owner: i64, order: i64, price: f64 },
    Cancelled { owner: i64, order: i64 },
    Expired { owner: Option<i64>, order: i64 },
}

pub trait MarketEvents: Send {
    fn market_order_placed(&mut self, char_id: i64, order_id: i64, type_id: i32, quantity: i64, price: IskAmount, is_buy: bool);
    fn market_order_filled(&mut self, order_id: i64, buyer_id: i64, seller_id: i64, type_id: i32, quantity: i64, price: IskAmount, details: infinity_service::facts::MarketFillDetails);
}

pub trait DepositReceipt: Sync {
    fn items(&self) -> impl Iterator<Item = &infinity_storage::dao::items::loading::Item> + Send;
}

pub trait MarketInventory: Send {
    type Receipt: DepositReceipt + Send;
    fn take_items(&mut self, ex: &(impl Executor + ?Sized), item: infinity_storage::dao::items::loading::Item, quantity: i64) -> impl Future<Output = Result<(), CallError>> + Send;
    fn deposit(&mut self, ex: &(impl Executor + ?Sized), sde: &Arc<infinity_sde::Sde>, personal: bool, owner: i64, location: i64, flag: i32, type_id: i32, quantity: i64, binding_owner: Option<i64>) -> impl Future<Output = Result<Self::Receipt, CallError>> + Send;
}

pub trait Runtime: Sync {
    type Outbox: Default + Notifications + WalletEvents + PlexNotices + OperationSink<MarketEffect> + MarketEvents + MarketInventory;
    fn dispatch<T>(&self, value: T, outbox: Self::Outbox) -> Result<T, CallError>;
}

/// Borrowed transport capture; business functions do not depend on the live client.
pub struct RequestContext<'a, C, R> {
    pub db: &'a C,
    pub world: &'a R,
    pub sde: &'a Arc<infinity_sde::Sde>,
    pub session: &'a Session,
}
fn journal_entry(actor: i64, kind: i32, owner1: i64, owner2: i64, order: Option<i64>, fill: Option<i64>, now: i64, side: i16) -> Entry<'static> {
    Entry { actor_id: actor, entry_type_id: kind, owner_id1: if kind == REF_MARKET_ESCROW || kind == REF_BROKER_FEE { actor } else { owner1 }, owner_id2: owner2,
        reference_id: if kind == REF_MARKET_ESCROW { ESCROW_AUTHORIZER_REFERENCE } else { fill.or(order).unwrap_or(0) }, created_at: now, description: "",
        market_transaction_id: fill, order_id: order, side }
}


pub fn round2(x: f64) -> f64 {
    (x * 100.0).round() / 100.0
}

/// `marketutil.ticks`: prices use two ISK decimals and four significant figures.
fn valid_price(price: f64) -> Result<f64, CallError> {
    if fees::valid_tick(price) { return Ok(price); }
    Err(notify_error(messages::INVALID_PRICE))
}

fn valid_duration(duration: i64, now: i64) -> bool {
    (0..=infinity_config::game().market.max_order_days).contains(&duration)
        && duration <= i32::MAX as i64
        && duration.checked_mul(FILETIME_DAY).and_then(|days| now.checked_add(days)).is_some()
}




// ---------------------------------------------------------------- trading

/// Trades run one at a time, so each sees the book as the last one left it. The
/// caller location is captured synchronously so diagnostics name the site that
/// asked for the lock; the returned future performs initialization, timing and
/// the actual lock wait on first poll.
#[track_caller]
pub fn lock() -> impl Future<Output = economy_lock::Guard> + Send {
    let caller = std::panic::Location::caller();
    async move {
        static LOCK: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();
        economy_lock::acquire(
            LOCK.get_or_init(Default::default), economy_lock::state(), caller,
        ).await
    }
}


pub(super) fn station(sde: &infinity_sde::Sde, id: i64) -> Result<Station, CallError> {
    let r = sde.map.station(id).ok_or_else(|| notify_error(messages::NO_MARKET_AT_LOCATION))?;
    Ok(market_station(r))
}

fn market_station(r: &infinity_sde::map::Station) -> Station {
    Station { id: r.station_id, system: r.solar_system_id.expect("station solar system is null"), constellation: r.constellation_id.expect("station constellation is null"), region: r.region_id.expect("station region is null"), owner: r.owner_id.unwrap_or(0) }
}

/// Stargate jumps from `from` to `to`, looking no further than `max`.
pub(super) fn jumps(g: &infinity_sde::map::Map, from: i64, to: i64, max: i64) -> Option<i64> {
    if from == to { return Some(0); }
    jump_distances(g, from, max, Some(to)).get(&to).copied()
}

/// Request-local shortest paths; bounded single-route callers stop at their target.
fn jump_distances(g: &infinity_sde::map::Map, from: i64, max: i64, target: Option<i64>) -> HashMap<i64, i64> {
    let mut distances = HashMap::from([(from, 0)]);
    let mut queue = vec![from];
    let mut head = 0;
    while head < queue.len() {
        let system = queue[head];
        head += 1;
        let distance = distances[&system];
        if target == Some(system) { break; }
        if distance >= max { continue; }
        for &next in g.jumps(system) {
            if let std::collections::hash_map::Entry::Vacant(entry) = distances.entry(next) {
                entry.insert(distance + 1);
                if target == Some(next) { return distances; }
                queue.push(next);
            }
        }
    }
    distances
}

/// May an order of `range` placed at `at` trade with something at `other`?
fn in_range(g: &infinity_sde::map::Map, range: i64, at: &Station, other: &Station) -> bool {
    match range {
        RANGE_STATION => at.id == other.id,
        RANGE_SOLAR_SYSTEM => at.system == other.system,
        r if r >= RANGE_REGION => at.region == other.region,
        r => at.region == other.region && jumps(g, at.system, other.system, r).is_some(),
    }
}
async fn my_order(db: &(impl Executor + ?Sized), char_id: i64, order_id: i64) -> Result<Order, CallError> {
    orders::my_order(db, char_id, order_id).await.map_err(db_err)?
        .ok_or_else(|| notify_error(messages::MARKET_ORDER_CLOSED))
}

async fn insert_order(db: &(impl Executor + ?Sized), o: &mut Order) -> Result<(), CallError> {
    o.id = orders::insert(db, o).await.map_err(db_err)?;
    Ok(())
}

/// Move a player's order to the history.
async fn close(db: &(impl Executor + ?Sized), o: &Order, state: i32, reason: orders::CloseReason, now: i64) -> Result<(), CallError> {
    if trading_dao::close(db, o, o.vol_remaining, infinity_core::isk::IskAmount::ZERO, 0, state, reason, now).await.map_err(db_err)? != 1 {
        return Err(notify_error(messages::MARKET_ORDER_CLOSED));
    }
    Ok(())
}
/// The client's order KeyVal (OnOwnOrdersChanged, BuyMultipleItems).
fn order_keyval(o: &Order) -> Value {
    keyval([
        ("orderID", Value::Int(o.id)),
        ("typeID", Value::Int(o.type_id as i64)),
        ("charID", o.char_id.map(Value::Int).unwrap_or(Value::None)),
        ("keyID", Value::Int(i64::from(o.wallet_key))),
        ("isCorp", Value::Bool(o.corporation_id.is_some())),
        ("escrow", Value::Float(o.escrow.wire_isk())),
        ("stationID", Value::Int(o.at.id)),
        ("solarSystemID", Value::Int(o.at.system)),
        ("regionID", Value::Int(o.at.region)),
        ("price", Value::Float(o.price.wire_isk())),
        ("range", Value::Int(o.range)),
        ("volEntered", Value::Int(o.vol_entered)),
        ("volRemaining", Value::Int(o.vol_remaining)),
        ("minVolume", Value::Int(o.min_volume)),
        ("bid", Value::Bool(o.bid)),
        ("duration", Value::Int(o.duration)),
        ("issueDate", Value::Int(o.issued.unwrap_or_else(|| filetime_day_start(filetime_now())))),
    ])
}

pub async fn dispatch<C: TransactionContext<R::Outbox>, R: Runtime>(c: &RequestContext<'_, C, R>, call: &Call<'_>) -> Option<CallResult> {
    market_proxy::dispatch(c, call).await
}

#[cfg(test)]
mod tests;
