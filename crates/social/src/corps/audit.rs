//! Corporation member audit production and `corpmgr.AuditMember` query.
//! Mirrors `corp_ui_member_auditing.py` using durable corporation event and role history tables.
//! History predating deployment is not reconstructed.
use infinity_core::{consts::ROLE_DIRECTOR, messages};
use infinity_storage::{dao::corporations::audit as dao, Executor, transaction::TransactionContext}; use infinity_service::call::{db_err, notify_error, Call, CallError, CallResult}; use infinity_service::values::keyval;
use marshal::Value;

/// `corp_ui_member_auditing.py:223-236` event identifiers.
pub const CREATED: i32 = 12;
pub const DISSOLVED: i32 = 13;
pub const LEFT: i32 = 14;
pub const APPLIED: i32 = 15;
pub const BECAME_CEO: i32 = 16;
pub const CEASED_CEO: i32 = 17;
pub const JOINED: i32 = 44;
/// `appConst.corpRoleAuditor`.
const ROLE_AUDITOR: i64 = 4096;
/// Server audit query policy: maximum entries per source per page.
const MAX_PAGE: i64 = 100;

pub async fn event(ex: &(impl Executor + ?Sized), character: i64, issuer: i64, corporation: i64, kind: i32, time: i64) -> Result<(), CallError> {
    dao::event(ex, character, issuer, corporation, kind, time).await.map_err(db_err)
}
pub async fn member_history<C: TransactionContext<()>>(db: &C, actor: i64, call: &Call<'_>) -> CallResult {
    let invalid = || notify_error(messages::CANNOT_MODIFY_MEMBER_ROLES);
    if call.args.len() != 4 { return Err(invalid()); }
    let [Some(target), Some(from), Some(to), Some(limit)] = [0, 1, 2, 3].map(|i| call.args[i].as_int()) else { return Err(invalid()); };
    if target <= 0 || from < 0 || from >= to || !(1..=MAX_PAGE).contains(&limit) { return Err(invalid()); }
    let corp = infinity_service::corporation::load(db, actor).await?.ok_or_else(invalid)?.corporation;
    db.transaction(
        |tx, _: &mut ()| Box::pin(async move {
            if !infinity_storage::dao::corporations::registry::lock_admission(tx, &[], &[corp], &[actor]).await.map_err(db_err)? { return Err(invalid()); }
            let authority = infinity_service::corporation::load(tx, actor).await?.ok_or_else(invalid)?;
            if !authority.live || authority.corporation != corp || authority.roles[0] & (ROLE_AUDITOR | ROLE_DIRECTOR) == 0 || !dao::target_visible(tx, corp, target).await.map_err(db_err)? { return Err(invalid()); }
            let events = dao::events(tx, corp, target, from, to, limit).await.map_err(db_err)?;
            let roles = dao::roles(tx, corp, target, from, to, limit).await.map_err(db_err)?;
            Ok(Value::tuple([
                Value::list(events.into_iter().map(|r| keyval([( "eventDateTime", Value::Int(r.time)), ("corporationID", Value::Int(r.corporation)), ("eventTypeID", Value::Int(i64::from(r.kind)))]))),
                Value::list(roles.into_iter().map(|r| keyval([( "changeTime", Value::Int(r.time)), ("corporationID", Value::Int(r.corporation)), ("charID", Value::Int(r.character)), ("issuerID", Value::Int(r.issuer)), ("oldRoles", Value::Int(r.old)), ("newRoles", Value::Int(r.new)), ("grantable", Value::Bool(r.grantable))]))),
            ]))
        }),
        |value, ()| std::future::ready(Ok(value)),
    ).await
}

