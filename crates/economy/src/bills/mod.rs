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

pub mod settlement;
pub mod settings;
pub mod maintenance;
use infinity_service::{call::{db_err, notify_error, CallError, CallResult}, values::keyval, corporation::{self, has as has_role_or_is_ceo}};
use infinity_storage::{Executor, dao::bills as bills_dao};
use infinity_core::{consts::{ROLE_ACCOUNTANT, ROLE_DIRECTOR, ROLE_JUNIOR_ACCOUNTANT, TYPE_OFFICE_RENTAL, BILL_TYPE_RENTAL as BILL_RENTAL, SETTLED_BILL_TYPES}, messages};
use marshal::Value;

pub fn bill_row(r: &bills_dao::Bill) -> Value {
    // corpBillsUtil.GetTextForBill reads a rental bill's externalID as the
    // typeOfficeRental type id and externalID2 as the station; the database keeps
    // the real office item id and projects it here. Other types keep their
    // stored externals; a missing one is the client's -1 sentinel.
    let missing = Some(-1);
    let (external, external2) = if r.bill_type == BILL_RENTAL {
        (Some(TYPE_OFFICE_RENTAL as i64), r.external_id2.or(missing))
    } else {
        (r.external_id.or(missing), r.external_id2.or(missing))
    };
    keyval([
        ("billID", Value::Int(r.bill_id)),
        ("billTypeID", Value::Int(r.bill_type as i64)),
        ("debtorID", Value::Int(r.debtor_id)),
        ("creditorID", Value::Int(r.creditor_id)),
        ("amount", Value::Float(r.amount.wire_isk())),
        ("dueDateTime", Value::Int(r.due)),
        ("interest", Value::Float(r.interest)),
        ("externalID", external.map(Value::Int).unwrap_or(Value::None)),
        ("externalID2", external2.map(Value::Int).unwrap_or(Value::None)),
        ("paid", Value::Bool(false)),
    ])
}
/// Current management authorization for a corporation or its executor alliance.
pub async fn authorize_read(db: &(impl Executor + ?Sized), me: i64, owner: i64) -> Result<(), CallError> {
    let authority = infinity_storage::dao::characters::roles::authorities(db, &[me]).await.map_err(db_err)?
        .into_iter().next();
    let management = match authority {
        Some(authority) => {
            // An alliance's bills belong to its current executor's authorized members.
            let managing_corp = if authority.corporation == owner {
                Some(authority.corporation)
            } else {
                infinity_storage::dao::alliances::executor_corp(db, owner).await.map_err(db_err)?
            };
            managing_corp == Some(authority.corporation)
                && (corporation::allows(&authority, authority.corporation, ROLE_ACCOUNTANT | ROLE_JUNIOR_ACCOUNTANT | ROLE_DIRECTOR)
                    || corporation::active_ceo(&authority, me))
        }
        None => false,
    };
    if !management {
        return Err(notify_error(messages::BILL_PAYMENT_PERMISSION_REQUIRED));
    }
    Ok(())
}

/// Unpaid bills `owner` owes (`creditor` false) or is owed.
pub async fn bills(db: &(impl Executor + ?Sized), me: i64, owner: i64, creditor: bool) -> CallResult {
    authorize_read(db, me, owner).await?;
    let rows = bills_dao::list(db, owner, creditor).await.map_err(db_err)?;
    Ok(Value::list(rows.iter().map(bill_row)))
}


/// An accountant, director or the CEO of `corp`.
pub async fn is_accountant(db: &(impl Executor + ?Sized), me: i64, corp: i64) -> Result<bool, CallError> {
    has_role_or_is_ceo(db, me, corp, ROLE_ACCOUNTANT | ROLE_DIRECTOR).await
}

