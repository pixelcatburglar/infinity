//! Sanctioned vote actions for `voteManager` (corp_ui_sanctionableactions.py): one
//! decided action per case, created when the close job finds a strict majority for
//! the affirmative option. `finish_in` runs inside the caller's close transaction;
//! `activate_in` lets the current active CEO execute an action inside its window.
//! The durable `corp.sanction.expire` job records a lapsed window and releases the
//! blueprint reservation through `expire_in`. Law acknowledgement, live presence
//! observation, dispatch and publication remain in the real upper runtime bridge.

use infinity_core::time::{filetime_now};
use super::*;
use infinity_storage::dao::corporations::{sanctions as dao, votes as vote_dao};
use infinity_storage::dao::corporations::registry;
use infinity_storage::dao::items::parent_locks::{LockRequest, LockStrength};
use infinity_core::messages::corporations as text;
use infinity_storage::jobs::Job;
use infinity_service::items::custody as destination;
/// Durable expiry job kind; the payload is the case ID as a JSON number.
pub const KIND: &str = "corp.sanction.expire";
fn job_id(case: i64) -> String { format!("{KIND}:{case}") }

fn invalid() -> CallError { votes::invalid() }

/// A strict majority of the weight actually cast for the affirmative option:
/// zero turnout and ties decide nothing.
fn affirmative_majority(options: &[vote_dao::OptionRow]) -> bool {
    let total: i64 = options.iter().map(|option| option.votes_for).sum();
    total > 0 && options.iter().any(|option| {
        option.option_id == vote_request::OPTION_POSITIVE && option.votes_for > total - option.votes_for
    })
}

/// Vote types whose decided affirmative creates an executable sanctioned action.
/// General votes keep their tallies as the only, read-only outcome.
fn actionable(vote_type: i64) -> bool {
    matches!(vote_type,
        vote_request::VOTE_CEO | vote_request::VOTE_SHARES | vote_request::VOTE_KICK
            | vote_request::VOTE_LOCKDOWN | vote_request::VOTE_UNLOCK)
}

fn action_expires(case: &vote_dao::Case, window: i64) -> Result<i64, CallError> {
    i128::from(case.ends).checked_add(i128::from(window)).and_then(|v| i64::try_from(v).ok())
        .ok_or_else(|| CallError::Internal(anyhow::anyhow!("sanctioned action deadline overflow")))
}

/// Release a case's blueprint reservation under the same item row lock that enacted
/// lock changes hold. The guarded update only clears a pointer still naming the item.
async fn release_reservation(ex: &(impl Executor + ?Sized), sde: &infinity_sde::Sde, case: &vote_dao::Case) -> Result<(), CallError> {
    let Some(item) = case.reserved_item_id else { return Ok(()) };
    let _locks = destination::lock_items(ex, sde, &[LockRequest { item_id: item, strength: LockStrength::Update }], &[item]).await?;
    vote_dao::release_reservation(ex, case.id, item).await.map_err(db_err)?;
    Ok(())
}

/// Decide `case` after its guarded close inside the caller's transaction. A CEO
/// election resolves through `close_election` against live eligibility, not the
/// execution window: a decided election must still hand over after a late
/// restart. Every other affirmative strict majority creates the unique
/// sanctioned action inside `expires` (or records it expired when the close job
/// ran past the whole window rather than granting a fresh one), and the
/// blueprint reservation is released when no live pending action keeps it.
pub(super) async fn finish_in(ex: &(impl Executor + ?Sized), sde: &infinity_sde::Sde, outbox: &mut impl runtime::GovernanceEffects, case: &vote_dao::Case, now: i64, window: i64) -> Result<(), CallError> {
    let options = vote_dao::options(ex, case.id).await.map_err(db_err)?;
    let won = actionable(case.vote_type) && affirmative_majority(&options);
    let mut live_action = false;
    if case.vote_type == vote_request::VOTE_CEO {
        close_election(ex, sde, outbox, case, &options, won, now, window).await?;
    } else if won {
        let expires = action_expires(case, window)?;
        let action = dao::Action {
            case_id: case.id, option_id: vote_request::OPTION_POSITIVE, expires,
            acted_upon: false, in_effect: false, time_acted_upon: None,
            time_rescinded: None, expired_at: None,
        };
        if dao::create(ex, &action).await.map_err(db_err)? {
            live_action = expires > now;
            if live_action {
                let job = Job { id: job_id(case.id), kind: KIND.into(), due_at: expires, payload: case.id.to_string() };
                infinity_storage::dao::jobs::schedule(ex, &job, filetime_now()).await.map_err(db_err)?;
            } else {
                dao::mark_expired(ex, case.id, now).await.map_err(db_err)?;
            }
            votes::notify(ex, outbox, case.corporation_id, case.id, "OnSanctionedActionChanged").await?;
        }
    }
    if !live_action {
        release_reservation(ex, sde, case).await?;
    }
    Ok(())
}

/// Finish a CEO election at close. A strict affirmative majority hands the
/// corporation over whenever the candidate is still eligible and this case still
/// owns the election pointer: the decided outcome does not expire with the
/// activation window, which only bounds manual execution. The election pointer
/// clears before the handover so the audit records the outgoing CEO's real
/// stored authority; success records one already-acted, in-effect action.
/// Anything else restores the frozen CEO's stored authority by clearing the
/// pointer; a corporation whose pointer already moved is left alone.
async fn close_election(ex: &(impl Executor + ?Sized), sde: &infinity_sde::Sde, outbox: &mut impl runtime::GovernanceEffects, case: &vote_dao::Case, options: &[vote_dao::OptionRow], won: bool, now: i64, window: i64) -> Result<(), CallError> {
    let Some(previous) = case.previous_ceo_id else { return Ok(()) };
    if won {
        let candidate = options.iter()
            .find(|option| option.option_id == vote_request::OPTION_POSITIVE)
            .and_then(|option| option.parameter)
            .ok_or_else(|| CallError::Internal(anyhow::anyhow!("ceo election case {} lacks its candidate option", case.id)))?;
        if ceo::eligible(ex, sde, case.corporation_id, candidate, now).await?
            && vote_dao::end_election(ex, case.corporation_id, case.id).await.map_err(db_err)?
        {
            ceo::handover_in(ex, sde, outbox, case.corporation_id, previous, candidate, case.creator_id, now).await?;
            let action = dao::Action {
                case_id: case.id, option_id: vote_request::OPTION_POSITIVE,
                expires: action_expires(case, window)?, acted_upon: true, in_effect: true,
                time_acted_upon: Some(now), time_rescinded: None, expired_at: None,
            };
            if !dao::create(ex, &action).await.map_err(db_err)? {
                return Err(CallError::Internal(anyhow::anyhow!("election action already recorded")));
            }
            votes::notify(ex, outbox, case.corporation_id, case.id, "OnSanctionedActionChanged").await?;
            return Ok(());
        }
    }
    if vote_dao::end_election(ex, case.corporation_id, case.id).await.map_err(db_err)?
        && case.previous_ceo_was_active == Some(true) {
        // The freeze removed real active authority, so restoring it is a real
        // session change; an inactive CEO's projection never moved.
        ceo::role_projection_changed_in(ex, outbox, case.corporation_id, previous).await?;
    }
    Ok(())
}

/// The action's winning option parameters as the immutable option row recorded
/// them; never the caller's own arguments.
pub async fn winning_option(ex: &(impl Executor + ?Sized), case: i64, option_id: i32) -> Result<vote_dao::OptionRow, CallError> {
    vote_dao::options(ex, case).await.map_err(db_err)?
        .into_iter().find(|option| option.option_id == option_id)
        .ok_or_else(invalid)
}

/// Execute the guarded action in the existing transaction. The upper bridge observes
/// live presence and marks its acknowledged law write at the original mutation point.
pub async fn activate_in<X, E, F, S>(
    tx: &X, sde: &Sde, outbox: &mut E,
    actor: i64, case_id: i64, kick_target: Option<i64>,
    online: impl FnOnce(i64) -> bool + Send, mark_written: impl FnOnce() + Send, settle: F,
) -> Result<Option<i64>, S>
where X: Executor + ?Sized, E: runtime::GovernanceEffects, S: From<CallError> + Send,
    F: for<'a> FnOnce(&'a X, &'a mut E) -> infinity_storage::transaction::TxFuture<'a, (), S> + Send,
{
            // Classify the admission set before locking: the case's corporation plus

            // the caller and the member an expulsion names.
            let case = vote_dao::case(tx, case_id).await.map_err(db_err)?.ok_or_else(invalid)?;
            let corporation = case.corporation_id;
            let winning = winning_option(tx, case_id,
                dao::get(tx, case_id).await.map_err(db_err)?.ok_or_else(invalid)?.option_id).await?;
            let mut characters = vec![actor];
            if case.vote_type == vote_request::VOTE_KICK {
                if let Some(target) = winning.parameter { characters.push(target); }
            }
            if !registry::lock_admission(tx, &[], &[corporation], &characters).await.map_err(db_err)? {
                return Err(CallError::Internal(anyhow::anyhow!("corporation association changed during sanctioned action")).into());
            }
            let case = vote_dao::lock_case(tx, case_id).await.map_err(db_err)?.ok_or_else(invalid)?;
            if case.corporation_id != corporation {
                return Err(CallError::Internal(anyhow::anyhow!("vote case corporation changed during sanctioned action")).into());
            }
            let action = dao::lock(tx, case_id).await.map_err(db_err)?.ok_or_else(invalid)?;
            if !permissions::is_active_ceo(tx, actor, case.corporation_id).await? {
                return Err(notify_error(text::SANCTION_AUTHORITY_REQUIRED).into());
            }
            if action.acted_upon { return Ok(None); }
            let now = filetime_now();
            if action.expired_at.is_some() || action.expires <= now {
                return Err(notify_error(text::SANCTION_EXPIRED).into());
            }
            let mut destination = None;
            mark_written();
            match case.vote_type {
                vote_request::VOTE_SHARES => {
                    let quantity = winning.parameter.ok_or_else(invalid)?;
                    shares::issue_in(tx, outbox, case.corporation_id, quantity).await?;
                }
                vote_request::VOTE_KICK => {
                    let target = winning.parameter.ok_or_else(invalid)?;
                    if kick_target != Some(target) { return Err(invalid().into()); }
                    destination = match exit::request(tx, || online(target), target, actor, case.corporation_id, now).await? {
                        exit::Admission::Ready => {
                            settle(tx, outbox).await?;
                            Some(leave_inner(tx, sde, outbox, target, actor, now).await?)
                        },
                        // The saved pending intent is the enacted outcome: the
                        // existing role-removal, presence and issuer rules finish it.
                        exit::Admission::AwaitRoleRemoval | exit::Admission::WaitUntil(_) | exit::Admission::AwaitSafePresence => None,
                        exit::Admission::Denied => return Err(notify_error(text::VOTE_TARGET_INVALID).into()),
                    };
                }
                vote_request::VOTE_LOCKDOWN | vote_request::VOTE_UNLOCK => {
                    let target = item_locks::Target {
                        item_id: winning.parameter.ok_or_else(invalid)?,
                        type_id: i32::try_from(winning.parameter1.ok_or_else(invalid)?).map_err(|_| invalid())?,
                        station_id: winning.parameter2.ok_or_else(invalid)?,
                    };
                    let action_kind = if case.vote_type == vote_request::VOTE_LOCKDOWN {
                        item_locks::Action::Lock
                    } else {
                        item_locks::Action::Unlock
                    };
                    item_locks::apply_in(tx, sde, outbox, case.corporation_id, case_id, target, action_kind, now).await?;
                }
                _ => return Err(invalid().into()),
            }
            if !dao::mark_acted(tx, case_id, now).await.map_err(db_err)? {
                return Err(CallError::Internal(anyhow::anyhow!("sanctioned action was marked concurrently")).into());
            }
            votes::notify(tx, outbox, case.corporation_id, case_id, "OnSanctionedActionChanged").await?;
            Ok(destination)
}

/// Restore the original durable expiry deadlines without extending an action window.
pub async fn seed_in(tx: &(impl Executor + ?Sized), now: i64) -> Result<(), CallError> {
    for deadline in dao::pending_deadlines(tx).await.map_err(db_err)? {
        let job = Job { id: job_id(deadline.case_id), kind: KIND.into(), due_at: deadline.due_at, payload: deadline.case_id.to_string() };
        infinity_storage::dao::jobs::seed(tx, &job, now).await.map_err(db_err)?;
    }
    Ok(())
}

/// Expire a pending action under admission, case and action locks in that order.
pub async fn expire_in(tx: &(impl Executor + ?Sized), sde: &Sde, outbox: &mut impl Notifications, case_id: i64) -> Result<(), CallError> {
                let Some(case) = vote_dao::case(tx, case_id).await.map_err(db_err)? else { return Ok(()) };
                if !registry::lock_admission(tx, &[], &[case.corporation_id], &[]).await.map_err(db_err)? {
                    return Err(CallError::Internal(anyhow::anyhow!("corporation association changed during sanction expiry")));
                }
                let Some(case) = vote_dao::lock_case(tx, case_id).await.map_err(db_err)? else { return Ok(()) };
                let Some(action) = dao::lock(tx, case_id).await.map_err(db_err)? else { return Ok(()) };
                if action.acted_upon || action.expired_at.is_some() { return Ok(()); }
                let now = filetime_now();
                if action.expires > now {
                    return Err(CallError::Internal(anyhow::anyhow!("sanction expiry invoked before its deadline")));
                }
                if dao::mark_expired(tx, case_id, now).await.map_err(db_err)? {
                    release_reservation(tx, sde, &case).await?;
                    votes::notify(tx, outbox, case.corporation_id, case_id, "OnSanctionedActionChanged").await?;
                }
                Ok(())
}
