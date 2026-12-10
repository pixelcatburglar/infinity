//! EVE mail and notifications (eve/client/script/ui/services/mail: mailSvc.py, notificationSvc.py).
//!
//! A message is stored once (game.mail_messages); each sender and recipient has a status row
//! (game.mail_status) with read/replied/forwarded/trashed bits and a label bitmask: Inbox,
//! Sent, Corporation and Alliance, then the character's own labels (game.mail_labels) at the
//! higher bits. The client keeps headers and bodies cached and syncs by message ID; bodies
//! travel zlib-compressed. The operator configures the maximum mail title length.
//! Mail reaches current corporation/alliance members and persistent mailing-list members.
//!
//! Notifications (game.notifications) are what other systems post for a character
//! (`notify`): a type, a sender and YAML data the client's formatter for that type reads.

pub mod delivery;
mod mail_mgr;
mod mailing_lists_mgr;
pub(super) mod mailing_lists;
mod notification_mgr;

use infinity_service::call::{notify_error, Call, CallError, CallResult};
pub mod runtime;
use runtime::{Context, CommunicationRuntime};
use infinity_storage::transaction::TransactionContext;
use marshal::Value;

pub(super) fn text_argument(v: &Value) -> Result<String, CallError> {
    match v {
        Value::Unicode(s) => Ok(s.clone()),
        Value::Bytes(s) => String::from_utf8(s.clone()).map_err(|_| notify_error(infinity_core::messages::mail::INVALID_ARGUMENT)),
        Value::SharedBytes(s) => std::str::from_utf8(s).map(str::to_owned).map_err(|_| notify_error(infinity_core::messages::mail::INVALID_ARGUMENT)),
        _ => Err(notify_error(infinity_core::messages::mail::INVALID_ARGUMENT)),
    }
}

/// `eve/common/lib/appConst.py`: `mailStatusMaskRead`.
pub(super) const STATUS_READ: i32 = 1;

/// `eve/common/lib/appConst.py`: `mailingListBlocked`.
pub(super) const ACCESS_BLOCKED: i16 = 0;
/// `eve/common/lib/appConst.py`: `mailingListAllowed`.
pub(super) const ACCESS_ALLOWED: i16 = 1;
/// `eve/common/lib/appConst.py`: `mailingListMemberMuted`.
pub(super) const ROLE_MUTED: i16 = 0;
/// `eve/common/lib/appConst.py`: `mailingListMemberDefault`.
pub(super) const ROLE_MEMBER: i16 = 1;
/// `eve/common/lib/appConst.py`: `mailingListMemberOperator`.
pub(super) const ROLE_OPERATOR: i16 = 2;
/// `eve/common/lib/appConst.py`: `mailingListMemberOwner`.
pub(super) const ROLE_OWNER: i16 = 3;
/// `eve/common/lib/appConst.py`: `mailingListMaxNameSize`.
pub(super) const MAX_LIST_NAME: usize = 60;
/// `eve/common/lib/appConst.py`: `mailinglistMaxMembers`.
pub(super) const MAX_MEMBERS: usize = 3000;
/// `eve/common/lib/appConst.py`: `mailinglistMaxMembersUpdated`.
pub(super) const MAX_MEMBER_BATCH: usize = 1000;
/// `eve/common/lib/appConst.py`: `mailMaxRecipients`.
pub(super) const MAX_RECIPIENTS: usize = 50;
/// `eve/common/lib/appConst.py`: `mailMaxSubjectSize`.
pub(super) const MAX_TITLE: usize = 150;
/// `eve/common/lib/appConst.py`: `mailMaxTaggedBodySize`.
pub(super) const MAX_BODY: usize = 10000;
/// `eve/common/lib/appConst.py`: `mailStatusMaskAutomated`.
pub(super) const STATUS_AUTOMATED: i32 = 32;


pub async fn dispatch<C: TransactionContext<R::Outbox>, R: CommunicationRuntime>(c: &Context<'_, C, R>, call: &Call<'_>) -> Option<CallResult> {
    match call.service {
        "mailMgr" => mail_mgr::dispatch(c, call).await,
        "mailingListsMgr" => mailing_lists_mgr::dispatch(c, call).await,
        "notificationMgr" => notification_mgr::dispatch(c, call).await,
        _ => None,
    }
}

