//! Ship insurance (insuranceSvc, bound per station; eve/client/script/ui/station/insurance,
//! eve/common/script/util/insuranceConst.py).
//!
//! A ship's insured value is its retail adjusted or average price (else its base price). A contract
//! (game.insurance) pays out `fraction` of that value when the ship is destroyed and costs
//! (fraction - 0.4) / 2 of it up front, as insuranceConst prices its packages from Basic
//! (0.5) to Platinum (1.0); it runs for 12 weeks. Destroyed ships pay their owner and post an
//! insurance payout notification.
//! Payout and policy issuance each commit their wallet journal, policy and notification writes atomically.

use infinity_service::call::{db_err, notify_error, value_id_list, Call, CallError, CallResult};
use infinity_service::{values::keyval, outbox::Notifications};
use crate::wallets::WalletEvents;
use infinity_storage::dao::insurance;
use std::sync::Arc;
use std::future::Future;
use infinity_core::time::filetime_now;
use infinity_core::consts::{CATEGORY_SHIP, FILETIME_DAY};
use infinity_storage::{Executor, transaction::TransactionContext};
use infinity_core::messages;
use marshal::Value;
use tracing::info;

/// Server insurance policy: twelve-week contract duration.
const CONTRACT_DAYS: i64 = 84;
/// Client insuranceConst package price base fraction.
const BASE_FRACTION: f64 = 0.4;
/// Client insuranceConst package price multiplier.
const FRACTION_INCREMENT: f64 = 0.5;
/// Client insuranceConst insurance package payout fractions.
const FRACTIONS: [f64; 6] = [0.5, 0.6, 0.7, 0.8, 0.9, 1.0];
/// Client notificationconst insurance payout type.
const NOTIFICATION_PAYOUT: i32 = 35;
/// Client notificationconst insurance issued type.
const NOTIFICATION_ISSUED: i32 = 55;
/// Client notificationconst insurance group.
const NOTIFICATION_GROUP_INSURANCE: i32 = 11;
/// SDE NPC corporations: Secure Commerce Commission signs insurance.
const INSURER: i64 = 1000132;
/// Server insurance quote policy: permitted absolute difference in ISK.
const QUOTE_TOLERANCE_ISK: f64 = 1.0;
/// Client appConst.refInsurance (both premiums and claims).
const REF_INSURANCE: i32 = 19;

/// What a ship type is insured for (the payout at fraction 1.0); 0 if it can't be insured.
fn value(sde: &infinity_sde::Sde, type_id: i32) -> f64 {
    let Some(ty) = sde.types.get(type_id).filter(|t| t.category_id == Some(CATEGORY_SHIP)) else { return 0.0; };
    let price = sde.prices.get(type_id);
    price_value(price.map(|p| p.adjusted), price.map(|p| p.average), ty.base_price)
}

fn price_value(adjusted: Option<f64>, average: Option<f64>, base: Option<f64>) -> f64 {
    adjusted.filter(|v| *v != 0.0).or_else(|| average.filter(|v| *v != 0.0)).or(base).unwrap_or(0.0)
}

fn contract_row(r: &insurance::Contract) -> Value {
    keyval([
        ("shipID", Value::Int(r.ship_id)),
        ("ownerID", Value::Int(r.owner_id)),
        ("fraction", Value::Float(r.fraction)),
        ("startDate", Value::Int(r.start_date)),
        ("endDate", Value::Int(r.end_date)),
    ])
}

/// `InsureShip(itemID, amount, isCorpItem, voidOld=False)`.
async fn insure<C, O, D, DFut>(db: &C, sde: &Arc<infinity_sde::Sde>, me: i64, call: &Call<'_>, dispatch: D) -> CallResult
where
    C: TransactionContext<O>,
    O: Default + Notifications + WalletEvents,
    D: FnOnce((), O) -> DFut + Send,
    DFut: Future<Output = Result<(), CallError>> + Send,
{
    let ship = call.args.first().and_then(|v| v.as_int()).unwrap_or(0);
    let amount = call.args.get(1).and_then(|v| v.as_float()).unwrap_or(0.0);
    let void_old = call.kwargs.get("voidOld").or(call.args.get(3)).is_some_and(|v| matches!(v, Value::Bool(true)) || v.as_int() == Some(1));
    let now = filetime_now();
    let sde = sde.clone();
    db.transaction(
        move |tx, outbox: &mut O| {
            let sde = sde.clone();
            Box::pin(async move {
            if !infinity_storage::dao::items::ship::lock_reload_ship(tx, ship).await.map_err(db_err)? {
                return Err(CallError::User { msg: messages::MSG_INS_COULD_NOT_FIND_ITEM.into(), dict: vec![] });
            }
            let Some(current) = infinity_service::items::load_items(tx, &sde, infinity_storage::dao::items::loading::ItemQuery::Id(ship)).await.map_err(db_err)?.pop() else {
                return Err(CallError::User { msg: messages::MSG_INS_COULD_NOT_FIND_ITEM.into(), dict: vec![] });
            };
            if current.owner_id != me || !current.singleton || current.category_id != CATEGORY_SHIP as i64 {
                return Err(notify_error(messages::INSURANCE_REQUIRES_OWN_ASSEMBLED_SHIP));
            }
            let full = value(&sde, current.type_id);
            let Some(fraction) = FRACTIONS.iter().copied().find(|f| (full * (f - BASE_FRACTION) * FRACTION_INCREMENT - amount).abs() < QUOTE_TOLERANCE_ISK) else {
                return Err(notify_error(messages::INSURANCE_QUOTE_EXPIRED));
            };
            if insurance::contract(tx, ship).await.map_err(db_err)?.is_some() && !void_old {
                return Err(CallError::User { msg: messages::MSG_INSURE_SHIP_FAILED_SINGLE_CONTRACT.into(), dict: vec![("ownerID".into(), Value::Int(me))] });
            }
            let type_id = current.type_id;
            super::wallets::journal::debit(tx, outbox, super::wallets::ownership::FinancialOwner::cash(me), infinity_core::isk::IskAmount::from_isk(amount)?, &infinity_storage::dao::wallets::journal::Entry {
                actor_id: me, entry_type_id: REF_INSURANCE, owner_id1: me, owner_id2: INSURER,
                reference_id: -current.location_id, created_at: now, description: "Insurance premium",
                market_transaction_id: None, order_id: None, side: 0,
            }).await?;
            issue_in(tx, outbox, ship, me, type_id, fraction, now).await?;
            Ok(())
            })
        },
        dispatch,
    ).await?;
    info!(target: "infinity_server::services::insurance", "insurance: {me} insured ship {ship} for {amount:.0} ISK");
    Ok(Value::None)
}

/// Shared issuance for paid policies and free authored crate policies.
async fn issue_in(ex: &(impl Executor + ?Sized), outbox: &mut (impl Notifications + ?Sized), ship: i64, owner: i64, type_id: i32, fraction: f64, now: i64) -> Result<(), CallError> {
    insurance::insure(ex, ship, owner, type_id, fraction, now, now + CONTRACT_DAYS * FILETIME_DAY).await.map_err(db_err)?;
    infinity_service::notifications::post(ex, outbox, owner, NOTIFICATION_ISSUED, NOTIFICATION_GROUP_INSURANCE, INSURER, &format!("{{itemID: {ship}, typeID: {type_id}}}")).await?;
    outbox.notify_pilot(owner, "OnShipInsured", vec![]);
    Ok(())
}

/// Caller creates and owns the new ship in this transaction; no premium is charged.
pub async fn issue_reward_in(ex: &(impl Executor + ?Sized), outbox: &mut (impl Notifications + ?Sized), ship: i64, owner: i64, type_id: i32, package: &str, now: i64) -> Result<(), CallError> {
    let index = infinity_sde::crates::rewards::INSURANCE_PACKAGES.iter().position(|name| *name == package)
        .ok_or_else(|| notify_error(messages::crates::METADATA_UNAVAILABLE))?;
    issue_in(ex, outbox, ship, owner, type_id, FRACTIONS[index], now).await
}

/// Consume an insurance contract and queue its payout in the ship loss transaction.
pub async fn ship_destroyed_in(
    ex: &(impl Executor + ?Sized), outbox: &mut (impl Notifications + WalletEvents + ?Sized), sde: &infinity_sde::Sde, ship: i64, now: i64,
) -> Result<infinity_core::isk::IskAmount, CallError> {
    let Some(r) = insurance::take_payout(ex, ship).await.map_err(db_err)? else { return Ok(infinity_core::isk::IskAmount::ZERO) };
    let (owner, type_id, fraction, end) = (r.owner_id, r.type_id, r.fraction, r.end_date);
    if end < now { return Ok(infinity_core::isk::IskAmount::ZERO); }
    let payout = super::market::round2(value(sde, type_id) * fraction);
    let posted = infinity_core::isk::IskAmount::from_isk(payout)?;
    super::wallets::journal::credit(ex, outbox, super::wallets::ownership::FinancialOwner::cash(owner), posted, &infinity_storage::dao::wallets::journal::Entry {
        actor_id: owner, entry_type_id: REF_INSURANCE, owner_id1: INSURER, owner_id2: owner,
        reference_id: i64::from(type_id), created_at: now, description: "Insurance claim",
        market_transaction_id: None, order_id: None, side: 1,
    }).await?;
    let data = format!("{{amount: {payout}, itemID: {ship}, typeID: {type_id}, payout: 0}}");
    infinity_service::notifications::post(ex, outbox, owner, NOTIFICATION_PAYOUT, NOTIFICATION_GROUP_INSURANCE, INSURER, &data).await?;
    Ok(posted)
}

pub async fn dispatch<C, O, D, DFut>(db: &C, sde: &Arc<infinity_sde::Sde>, me: i64, call: &Call<'_>, dispatch: D) -> Option<CallResult>
where
    C: TransactionContext<O>,
    O: Default + Notifications + WalletEvents,
    D: FnOnce((), O) -> DFut + Send,
    DFut: Future<Output = Result<(), CallError>> + Send,
{
    if call.service != "insuranceSvc" {
        return None;
    }
    Some(match call.method {
        "GetInsurancePrice" => Ok(Value::Float(value(sde, call.args.first().and_then(|v| v.as_int()).unwrap_or(0) as i32))),
        "GetInsurancePrices" => {
            let types = value_id_list(call.args.first());
            let mut out = vec![];
            for t in types {
                out.push((Value::Int(t), Value::Float(value(sde, t as i32))));
            }
            Ok(Value::Dict(out))
        }
        // GetContracts(includeCorp=0): the character's (corporations insure nothing yet).
        "GetContracts" => {
            if call.args.first().and_then(|v| v.as_int()).unwrap_or(0) != 0 {
                return Some(Ok(Value::list([])));
            }
            match insurance::contracts(db, me, filetime_now()).await {
                Ok(rows) => Ok(Value::list(rows.iter().map(contract_row))),
                Err(e) => Err(db_err(e)),
            }
        }
        "GetContractForShip" => {
            let ship = call.args.first().and_then(|v| v.as_int()).unwrap_or(0);
            match insurance::active_contract(db, ship, filetime_now()).await {
                Ok(r) => Ok(r.map(|r| contract_row(&r)).unwrap_or(Value::None)),
                Err(e) => Err(db_err(e)),
            }
        }
        "InsureShip" => insure::<C, O, _, _>(db, sde, me, call, dispatch).await,
        "UnInsureShip" => {
            let ship = call.args.first().and_then(|v| v.as_int()).unwrap_or(0);
            db.transaction(
                |tx, outbox: &mut O| Box::pin(async move {
                    if !infinity_storage::dao::items::ship::lock_reload_ship(tx, ship).await.map_err(db_err)? { return Ok(()); }
                    insurance::uninsure(tx, ship, me).await.map_err(db_err)?;
                    outbox.notify_pilot(me, "OnShipInsured", vec![]);
                    Ok(())
                }),
                dispatch,
            ).await.map(|()| Value::None)
        }
        _ => return None,
    })
}

#[cfg(test)] mod tests;
