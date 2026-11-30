//! Kill-right lifecycle and durable expiry, mirroring the client kill-right UI.
//! Rights are persisted in game.kill_rights; suspect flags remain in memory.
use super::*;
use infinity_core::messages;
use {infinity_storage::{dao::kill_rights as dao, jobs::Job, Executor}, crate::{db::{Db, outbox::{dispatch_world, Outbox}}, scheduler, space::World}};
use infinity_core::time::filetime_now;
use infinity_service::call::{db_err, notify_error, CallError};
use infinity_economy::market;
use marshal::Value;
use std::{future::Future, pin::Pin, sync::Arc};

use infinity_economy::bounty::rights::{self as business, EXPIRY_KIND, row, sale_price};
fn viewer(c: &Client) -> Vec<i64> {
    ["charid", "corpid", "allianceid"].iter().filter_map(|key| c.session.int(key)).collect()
}
pub(super) async fn mine(c: &Client) -> CallResult {
    let me = c.session.int("charid").unwrap_or(0);
    Ok(Value::list(dao::mine(&c.db, me, filetime_now()).await.map_err(db_err)?.iter().map(row)))
}
pub(super) async fn visible(c: &Client, targets: &[i64]) -> CallResult {
    Ok(Value::list(dao::visible(&c.db, targets, &viewer(c), filetime_now()).await.map_err(db_err)?.iter().map(row)))
}

/// Earn one character kill right inside the caller's already-open transaction.
/// `now` and `expiry` are the accepted offense's frozen times, never a retry clock.
pub(in crate::services) async fn earn_in<X: Send>(tx: &(impl Executor + ?Sized), outbox: &mut Outbox<X>, from: i64, to: i64, now: i64, expiry: i64) -> Result<(), CallError> {
    business::earn_in::<Expiry>(tx, outbox, from, to, now, expiry).await
}


pub(in crate::services) fn expire(db: Db, _world: Arc<World>, job: Job) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send>> {
    Box::pin(async move {
        let id: i64 = job.payload.parse()?;
        dao::delete_expired(&db, id, filetime_now()).await?;
        Ok(())
    })
}

pub(super) async fn sell(c: &Client, id: i64, price: f64, restriction: Option<i64>) -> CallResult {
    let price = sale_price(price).ok_or_else(|| notify_error(messages::bounty::INVALID_PRICE))?;
    let me = c.session.int("charid").unwrap_or(0);
    let now = filetime_now();
    c.db.transaction(|tx, outbox: &mut Outbox| Box::pin(async move {
        business::sell_in(tx, outbox, me, id, price, restriction, now).await
    }), |value, outbox| async move { dispatch_world(value, outbox, &c.world) }).await
}

pub(super) async fn cancel(c: &Client, id: i64, target: i64) -> CallResult {
    let me = c.session.int("charid").unwrap_or(0);
    let now = filetime_now();
    c.db.transaction(|tx, outbox: &mut Outbox| Box::pin(async move {
        business::cancel_in(tx, outbox, me, id, target, now).await
    }), |value, outbox| async move { dispatch_world(value, outbox, &c.world) }).await
}

pub(super) async fn buy(c: &Client, id: i64, price: f64) -> CallResult {
    let me = c.session.int("charid").unwrap_or(0);
    let viewers = viewer(c);
    let _lock = market::lock().await;
    let now = filetime_now();
    c.db.transaction(|tx, outbox: &mut Outbox| {
        let viewers = viewers.clone();
        Box::pin(async move {
            business::buy_in(tx, outbox, me, id, price, &viewers, now).await
        })
    }, |(target, until, buyback), outbox| async move {
        dispatch_world((), outbox, &c.world)?;
        if !buyback {
            if let Some(until) = until { super::super::crimewatch::flag_suspect(&c.world, target, until).await; }
            c.world.notify_pilot(me, "OnKillRightActivated", vec![]);
        }
        Ok(Value::None)
    }).await
}

pub(super) async fn activate(c: &Client, id: i64) -> CallResult {
    let me = c.session.int("charid").unwrap_or(0);
    let now = filetime_now();
    c.db.transaction(|tx, _outbox: &mut Outbox| Box::pin(async move {
        business::activate_in(tx, me, id, now).await
    }), |(target, until), outbox| async move {
        dispatch_world((), outbox, &c.world)?;
        if let Some(until) = until { super::super::crimewatch::flag_suspect(&c.world, target, until).await; }
        c.world.notify_pilot(me, "OnKillRightActivated", vec![]);
        Ok(Value::None)
    }).await
}

struct Expiry;
impl business::ExpiryScheduler for Expiry {
    fn schedule(ex: &(impl Executor + ?Sized), id: i64, expiry: i64) -> impl Future<Output = Result<(), CallError>> + Send {
        async move {
            let job = Job { id: format!("{EXPIRY_KIND}:{id}"), kind: EXPIRY_KIND.into(), due_at: expiry, payload: id.to_string() };
            scheduler::schedule(ex, &job).await.map_err(db_err)?;
            Ok(())
        }
    }
}
