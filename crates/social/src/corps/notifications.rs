//! Persistent corporation application and governance notices, plus the role-only
//! session projection, using the existing mail notification producer and notificationUtil.py/notificationconst.py types.
//! Rows are written in the caller's transaction and roll back with its business change.
use super::*;

/// notificationconst notificationGroupCorp.
const GROUP_CORP: i32 = 3;
/// notificationconst notificationTypeCorpAppNew.
const NEW: i32 = 16;
/// notificationconst notificationTypeCorpAppReject.
const REJECT: i32 = 17;
/// notificationconst notificationTypeCorpAppAccept.
const ACCEPT: i32 = 18;
/// notificationconst notificationTypeCharAppAccept.
const CHAR_ACCEPT: i32 = 128;
/// notificationconst notificationTypeCharAppReject.
const CHAR_REJECT: i32 = 129;
/// notificationconst notificationTypeCharAppWithdraw.
const CHAR_WITHDRAW: i32 = 130;
/// notificationconst notificationTypeCorpAppInvited.
const INVITED: i32 = 139;
/// notificationconst notificationTypeCorpAppCustomReject.
const CUSTOM_REJECT: i32 = 142;
/// notificationconst CharLeftCorpMsg, CorpNewCEOMsg, CorpLiquidationMsg and CorpKicked.
const LEFT: i32 = 21;
const NEW_CEO: i32 = 22;
/// notificationconst.py type 26, read by notificationUtil.py as {corpID}: the sitting
/// CEO's active authority was revoked.
const CEO_REVOKED: i32 = 26;
const LIQUIDATION: i32 = 85;
const KICKED: i32 = 92;

pub async fn kicked(db: &(impl Executor + ?Sized), outbox: &mut impl Notifications, receiver: i64, corporation: i64) -> Result<(), CallError> {
    let payload = serde_json::json!({"corpID": corporation}).to_string();
    infinity_service::notifications::post(db, outbox, receiver, KICKED, GROUP_CORP, corporation, &payload).await
}

pub async fn voluntary(db: &(impl Executor + ?Sized), outbox: &mut impl Notifications, character: i64, corporation: i64) -> Result<(), CallError> {
    let payload = serde_json::json!({"corpID": corporation}).to_string();
    for receiver in registry::application_managers(db, corporation, ROLE_PERSONNEL_MANAGER | ROLE_DIRECTOR).await.map_err(db_err)? {
        infinity_service::notifications::post(db, outbox, receiver, LEFT, GROUP_CORP, character, &payload).await?;
    }
    Ok(())
}

pub async fn ceo(db: &(impl Executor + ?Sized), outbox: &mut impl Notifications, receivers: &[i64], corporation: i64) -> Result<(), CallError> {
    let payload = serde_json::json!({"corpID": corporation}).to_string();
    for &receiver in receivers {
        infinity_service::notifications::post(db, outbox, receiver, NEW_CEO, GROUP_CORP, corporation, &payload).await?;
    }
    Ok(())
}

/// Sent to the sitting CEO whose active authority a CEO election froze.
pub async fn ceo_revoked(db: &(impl Executor + ?Sized), outbox: &mut impl Notifications, receiver: i64, corporation: i64) -> Result<(), CallError> {
    let payload = serde_json::json!({"corpID": corporation}).to_string();
    infinity_service::notifications::post(db, outbox, receiver, CEO_REVOKED, GROUP_CORP, corporation, &payload).await
}

pub async fn liquidation(db: &(impl Executor + ?Sized), outbox: &mut impl Notifications, receivers: &[i64], corporation: i64) -> Result<(), CallError> {
    let payload = serde_json::json!({"corpID": corporation}).to_string();
    for &receiver in receivers {
        infinity_service::notifications::post(db, outbox, receiver, LIQUIDATION, GROUP_CORP, corporation, &payload).await?;
    }
    Ok(())
}

pub async fn application(db: &(impl Executor + ?Sized), outbox: &mut impl Notifications, row: &registry::Application) -> Result<(), CallError> {
    let (kind, managers) = match row.status {
        APP_APPLIED => (NEW, true),
        APP_INVITED_BY_CORPORATION => (INVITED, false),
        APP_ACCEPTED_BY_CORPORATION => (ACCEPT, false),
        APP_REJECTED_BY_CORPORATION if !row.custom_message.is_empty() => (CUSTOM_REJECT, false),
        APP_REJECTED_BY_CORPORATION => (REJECT, false),
        APP_ACCEPTED_BY_CHARACTER => (CHAR_ACCEPT, true),
        APP_REJECTED_BY_CHARACTER => (CHAR_REJECT, true),
        APP_WITHDRAWN_BY_CHARACTER => (CHAR_WITHDRAW, true),
        _ => return Ok(()),
    };
    let payload = if kind == CUSTOM_REJECT {
        serde_json::json!({"corpID": row.corporation_id, "customMessage": row.custom_message}).to_string()
    } else {
        serde_json::json!({"corpID": row.corporation_id}).to_string()
    };
    let recipients = if managers {
        registry::application_managers(db, row.corporation_id, ROLE_PERSONNEL_MANAGER | ROLE_DIRECTOR).await.map_err(db_err)?
    } else {
        vec![row.character_id]
    };
    let sender = if managers { row.character_id } else { row.corporation_id };
    for receiver in recipients {
        infinity_service::notifications::post(db, outbox, receiver, kind, GROUP_CORP, sender, &payload).await?;
    }
    Ok(())
}

/// Queue the role-only session projection in its existing field order.
pub fn role_projection(outbox: &mut impl Notifications, character: i64, roles: [i64; 4]) {
    let names = ["corprole", "rolesAtAll", "rolesAtHQ", "rolesAtBase", "rolesAtOther"];
    let masks = [roles[0], roles[0], roles[1], roles[2], roles[3]];
    outbox.notify_pilot(character, "__session", names.into_iter().zip(masks).map(|(name, value)| Value::tuple([Value::str(name), Value::Int(value)])).collect());
}
