//! Bills (billMgr; bound allianceRegistry's GetBills/PayBill): what corporations, alliances
//! and characters owe, in game.bills, using startup SDE station data for office landlords.
//!
//! Office renewal is billed before its boundary U and covers [U, U+period);
//! paying while the term is still live extends exactly from U. Alliance
//! maintenance snapshots each period at its start and is due at its end.
//! A corporation can have its accountants' chosen bill types paid automatically
//! from a wallet division; alliance settings live on the alliance row and are
//! settled by its current executor corporation. Alliance fees and periods are
//! authored Lua/JSON policy; office advance billing and scan cadence are deployment
//! settings. The durable scheduler retries internal errors and resumes closure.

use infinity_service::call::{notify_error, Call, CallResult};
use infinity_economy::bills::{bills, settings};
use crate::client::Client;
use infinity_core::{consts::ACCOUNT_CASH, messages};
use marshal::Value;

pub(super) mod maintenance;
pub(super) mod settlement;


pub async fn dispatch(c: &mut Client, call: &Call<'_>) -> Option<CallResult> {
    if call.service != "billMgr" {
        return None;
    }
    let me = c.session.int("charid").unwrap_or(0);
    let corp = c.session.int("corpid").unwrap_or(0);
    let (db, world) = (&c.db, &*c.world);
    let int = |i: usize| call.args.get(i).and_then(|v| v.as_int());
    Some(match call.method {
        "GetCorporationBills" => bills(db, me, corp, false).await,
        "GetCorporationBillsReceivable" => bills(db, me, corp, true).await,
        // PayCorporationBill(billID, fromAccountKey=...)
        "PayCorporationBill" => {
            let key = match call.kwargs.get("fromAccountKey").or_else(|| call.args.get(1)) {
                Some(value) => match value.as_int().and_then(|key| i32::try_from(key).ok()) {
                    Some(key) => key,
                    None => return Some(Err(notify_error(messages::BILL_PAYMENT_PERMISSION_REQUIRED))),
                },
                None => ACCOUNT_CASH,
            };
            settlement::pay(db, world, int(0).unwrap_or(0), infinity_economy::bills::settlement::Payer::Corporation { actor: me, corporation: corp, key }).await.map(|_| Value::None)
        }
        "CharPayBill" => {
            let bill = int(0).unwrap_or(0);
            settlement::pay(db, world, bill, infinity_economy::bills::settlement::Payer::Character { actor: me }).await.map(|_| Value::None)
        }
        // {ownerID: {billTypeID: bool, 'divisionID': accountKey}}
        "GetAutomaticPaySettings" => settings::read(db, me).await,
        // SendAutomaticPaySettings({ownerID: {billTypeID: bool, 'divisionID': accountKey}})
        "SendAutomaticPaySettings" => settings::save(db, me, call.args.first()).await.map(|_| Value::None),
        _ => return None,
    })
}
#[cfg(all(test, any(feature = "tests-economy", feature = "tests-social")))]
pub(super) mod tests;
