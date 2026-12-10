//! Calendar services (eve/client/script/ui/services/eveCalendarsvc.py).
//! Events and responses use game.calendar_events and game.calendar_responses.
//! The operator configures event title, description and initial invitee limits.
//! Organization access follows current membership; no scheduled events or automated events are authored here.
mod calendar_mgr;
mod calendar_proxy;
mod access;

use infinity_service::call::{db_err, notify_error, value_id_list, value_text, Call, CallError, CallResult}; use infinity_service::values::keyval;
use crate::mail::runtime::{Context, CommunicationRuntime};
use infinity_storage::transaction::TransactionContext;
use infinity_service::outbox::Notifications;
use infinity_core::consts::{FILETIME_SECOND, FILETIME_UNIX_EPOCH};
use infinity_storage::dao::calendar as dao;
use infinity_core::messages;
use marshal::{DbRowDescriptor, DbType, Value};

const RESPONSE_DELETED: i32 = 1;
const RESPONSE_UNDECIDED: i32 = 3;
const RESPONSE_ACCEPTED: i32 = 4;
// Client eve.common.lib.appConst event response values.
const RESPONSE_DECLINED: i32 = 2;
const RESPONSE_MAYBE: i32 = 5;

pub async fn dispatch<C: TransactionContext<R::Outbox>, R: CommunicationRuntime>(c: &Context<'_, C, R>, call: &Call<'_>) -> Option<CallResult> {
    if matches!(call.service, "calendarMgr" | "calendarProxy") && (call.bound || c.session.int("charid").unwrap_or(0) <= 0) {
        return Some(Err(notify_error(messages::CALENDAR_EVENT_NOT_FOUND)));
    }
    match call.service {
        "calendarProxy" => calendar_proxy::dispatch(c, call).await,
        "calendarMgr" => calendar_mgr::dispatch(c, call).await,
        _ => None,
    }
}
