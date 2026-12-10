//! Corporation exit admission and durable intent policy for corpRegistry.
//! Uses current membership, projected roles and stored docking/cooldown facts. The caller
//! supplies its live online observation and an earned-right settlement hook invoked
//! only after exact exit admission; law acknowledgement and publication stay upper.
use super::*;
use infinity_service::call::user_error;
use std::future::Future;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Admission { Denied, AwaitRoleRemoval, WaitUntil(i64), AwaitSafePresence, Ready }
fn has_rights(a: &permissions::Authority) -> bool { a.roles.iter().chain(a.grantable.iter()).any(|mask| *mask != 0) }

pub fn deadline(removed: i64) -> Result<i64, CallError> {
    let ticks = i128::from(infinity_config::game().corporations.role_removal_cooldown_secs) * i128::from(FILETIME_SECOND);
    i128::from(removed).checked_add(ticks).and_then(|v| i64::try_from(v).ok()).ok_or_else(|| CallError::Internal(anyhow::anyhow!("corporation role removal deadline overflow")))
}

pub async fn admit(ex: &(impl Executor + ?Sized), online: impl FnOnce() -> bool + Send, target: i64, issuer: i64, expected: i64, self_request: bool, now: i64) -> Result<Admission, CallError> {
    let Some(authority) = permissions::load(ex, target).await? else { return Ok(Admission::Denied) };
    if !authority.live || authority.corporation != expected || !is_player_corp(expected) || (authority.ceo == Some(target) && !self_request) { return Ok(Admission::Denied) }
    if !self_request {
        let Some(actor) = permissions::load(ex, issuer).await? else { return Ok(Admission::Denied) };
        if actor.corporation != expected || !actor.live || actor.roles[0] & ROLE_DIRECTOR == 0 { return Ok(Admission::Denied) }
    } else if authority.ceo == Some(target) { return Ok(Admission::Denied) }
    if has_rights(&authority) { return Ok(Admission::AwaitRoleRemoval) }
    let (station, removed) = registry::exit_facts(ex, target).await.map_err(db_err)?;
    if let Some(removed) = removed {
        let deadline = deadline(removed)?;
        if now < deadline { return Ok(Admission::WaitUntil(deadline)); }
    }
    Ok(if online() && station.is_none() { Admission::AwaitSafePresence } else { Admission::Ready })
}

pub async fn request(ex: &(impl Executor + ?Sized), online: impl FnOnce() -> bool + Send, target: i64, issuer: i64, corp: i64, now: i64) -> Result<Admission, CallError> {
    let result = admit(ex, online, target, issuer, corp, false, now).await?;
    match result {
        Admission::Ready | Admission::Denied => Ok(result),
        Admission::AwaitRoleRemoval | Admission::WaitUntil(_) | Admission::AwaitSafePresence => {
            if infinity_storage::dao::corporations::pending_kicks::get(ex, corp, target).await.map_err(db_err)?.is_some() {
                // A repeated request is idempotent: preserve the original
                // identity and never recreate a consumed due-in-space job.
                return Ok(result);
            }
            let eligible_at = match result {
                Admission::WaitUntil(at) => Some(at),
                Admission::AwaitSafePresence => Some(now),
                _ => None,
            };
            let row = infinity_storage::dao::corporations::pending_kicks::PendingKick { corporation_id: corp, character_id: target, issuer_id: issuer, requested_at: now, eligible_at, reason: 1 };
            infinity_storage::dao::corporations::pending_kicks::upsert(ex, &row).await.map_err(db_err)?;
            if row.eligible_at.is_some() {
                super::pending_kicks::schedule(ex, &row).await.map_err(db_err)?;
            } else {
                super::pending_kicks::cancel(ex, &row).await.map_err(db_err)?;
            }
            Ok(result)
        }
    }
}
pub fn refusal(result: Admission) -> CallError {
    match result {
        Admission::Denied => user_error("CrpCantQuitDefaultCorporation", Vec::new()),
        Admission::AwaitRoleRemoval => user_error("CrpCantQuitNotInStasis", Vec::new()),
        Admission::WaitUntil(deadline) => user_error("CrpCantQuitNotInStasis", vec![("deadline".into(), marshal::Value::Int(deadline))]),
        Admission::AwaitSafePresence => user_error("CrpCanNotQuitMemberInSpace", Vec::new()),
        Admission::Ready => notify_error(infinity_core::messages::CANNOT_LEAVE_NPC_CORP),
    }
}
pub fn job_id(character: i64) -> String { format!("corporations.pending_kick:{character}") }

/// Execute or maintain an admitted exit intent inside the caller's law-fenced transaction.
pub async fn execute_in<X, E, F, S>(tx: &X, sde: &Sde, outbox: &mut E, expected: i64, target: i64, issuer: i64, stamp: Option<i64>, now: i64, online: impl Fn() -> bool + Send + Sync, mark_written: impl FnOnce() + Send, settle: F) -> Result<(Admission, Option<i64>), S>
where X: Executor + ?Sized, E: runtime::GovernanceEffects, S: From<CallError> + Send,
    F: for<'a> FnOnce(&'a X, &'a mut E) -> infinity_storage::transaction::TxFuture<'a, (), S> + Send,
{
                if !infinity_storage::dao::corporations::registry::lock_admission(tx, &[], &[expected], &[issuer, target]).await.map_err(db_err)? {
                    return Err(CallError::Internal(anyhow::anyhow!("corporation association changed during pending kick execution")).into());
                }
                infinity_storage::dao::characters::selection::lock_character(tx, target).await.map_err(db_err)?;
                let pending = infinity_storage::dao::corporations::pending_kicks::get(tx, expected, target).await.map_err(db_err)?;
                if let Some(stamp) = stamp {
                    if pending.as_ref().is_none_or(|row| row.issuer_id != issuer || row.requested_at != stamp) {
                        return Ok((Admission::Denied, None));
                    }
                }
                let admission = admit(tx, &online, target, issuer, expected, target == issuer, now).await?;
                let mut destination = None;
                mark_written();
                match admission {
                    Admission::Ready => {
                        settle(tx, outbox).await?;
                        destination = Some(super::leave_inner(tx, &sde, outbox, target, issuer, now).await?);
                        if let Some(row) = pending {
                            super::pending_kicks::cancel(tx, &row).await.map_err(db_err)?;
                            infinity_storage::dao::corporations::pending_kicks::delete(tx, expected, target).await.map_err(db_err)?;
                        }
                    }
                    Admission::Denied if stamp.is_some() => {
                        if let Some(row) = pending {
                            super::pending_kicks::cancel(tx, &row).await.map_err(db_err)?;
                            infinity_storage::dao::corporations::pending_kicks::delete(tx, expected, target).await.map_err(db_err)?;
                        }
                    }
                    Admission::AwaitRoleRemoval | Admission::WaitUntil(_) | Admission::AwaitSafePresence if target != issuer && stamp.is_none() => {
                        request(tx, &online, target, issuer, expected, now).await?;
                    }
                    _ => {}
                }
                Ok((admission, destination))
}

/// The corporation UI's leave status, evaluated against current membership.
pub async fn can_leave(ex: &(impl Executor + ?Sized), me: i64, online: impl FnOnce() -> bool + Send) -> CallResult {
    let result = match membership(ex, me).await {
        Ok((corp, _)) => admit(ex, online, me, me, corp, true, filetime_now()).await,
        Err(error) => Err(error),
    };
    match result {
        Ok(Admission::Ready) => Ok(Value::tuple([Value::Bool(true), Value::None, Value::None])),
        Ok(Admission::AwaitRoleRemoval) => Ok(Value::tuple([Value::Bool(false), Value::str("CrpCantQuitNotInStasis"), Value::None])),
        Ok(Admission::WaitUntil(deadline)) => Ok(Value::tuple([Value::Bool(false), Value::str("CrpCantQuitNotInStasis"), Value::Int(deadline)])),
        Ok(Admission::AwaitSafePresence) => Ok(Value::tuple([Value::Bool(false), Value::str("CrpCanNotQuitMemberInSpace"), Value::None])),
        Ok(Admission::Denied) => Ok(Value::tuple([Value::Bool(false), Value::str("CrpCantQuitDefaultCorporation"), Value::None])),
        Err(error) => Err(error),
    }
}

pub async fn can_kick(ex: &(impl Executor + ?Sized), me: i64, target: i64, online: impl FnOnce() -> bool + Send) -> CallResult {
    let (corp, _) = membership(ex, me).await?;
    admit(ex, online, target, me, corp, false, filetime_now()).await.map(|result| Value::Bool(!matches!(result, Admission::Denied)))
}

/// Apply the RPC's ordered, deduplicated kick list through the real law-fenced executor.
pub async fn kick_members<F, Fut>(call: &Call<'_>, me: i64, execute: F) -> CallResult
where F: Fn(i64) -> Fut, Fut: Future<Output = Result<Admission, CallError>> {
    let mut targets = match call.method {
        "KickOutMember" => call.args.first().and_then(Value::as_int).into_iter().collect(),
        _ => infinity_service::call::value_id_list(call.args.first()),
    };
    targets.sort_unstable();
    targets.dedup();
    if call.method == "KickOutMembers" && targets.binary_search(&me).is_ok() {
        return Err(user_error(messages::corporations::CANNOT_KICK_SELF_IN_MULTIKICK, Vec::new()));
    }
    let mut kicked = Vec::new();
    let mut not_kicked = Vec::new();
    for target in targets {
        let result = execute(target).await?;
        if call.method == "KickOutMember" {
            if matches!(result, Admission::Denied) { return Err(refusal(result)); }
            return Ok(Value::None);
        }
        match result {
            Admission::Denied | Admission::AwaitRoleRemoval | Admission::WaitUntil(_) | Admission::AwaitSafePresence => not_kicked.push(Value::Int(target)),
            Admission::Ready => kicked.push(Value::Int(target)),
        }
    }
    Ok(Value::dict([("kicked", Value::list(kicked)), ("notKicked", Value::list(not_kicked))]))
}
