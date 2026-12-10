//! Committed corporation-project notices and their authorized audiences.
//! Mirrors `corporation/client/goals/goalMessenger.py`; payload encoding is owned
//! by the gateway. Current membership and persisted earned rights determine the
//! public terminal audience. Private contribution history is never replayed.
use std::sync::Arc;
use infinity_storage::{Executor, dao::projects::{ProjectRow, participants}};
use infinity_wire::protocol::target_group::Target;
use crate::{db::outbox::Outbox, gateway::{corporation_projects::{model::{GoalSnapshot, Notice}, encode_notice}, notices::{GatewayNotice, producer_error}}, lua::content::corporation_projects::model::Timestamp};
use super::{Error, model::uuid};

fn target(value: i64, corporation: bool) -> Result<Target, Error> {
    let value = u32::try_from(value).map_err(|error| Error::Internal(infinity_service::call::CallError::Internal(error.into())))?;
    Ok(if corporation { Target::Corporation(value) } else { Target::Character(value) })
}
fn queue<E>(outbox: &mut Outbox<E>, recipient: Target, notice: Notice) -> Result<(), Error> {
    let payload = encode_notice(&notice).map_err(|error| Error::Internal(producer_error(error)))?;
    outbox.notify_gateway(GatewayNotice::new(recipient, &payload).map_err(|error| Error::Internal(producer_error(error)))?);
    Ok(())
}
async fn active_members(ex: &(impl Executor + ?Sized), corporation: i64) -> Result<Arc<[i64]>, Error> {
    let mut members = infinity_storage::dao::characters::members::active_ids(ex, corporation).await?;
    members.sort_unstable();
    members.dedup();
    Ok(members.into())
}
async fn public<E: Send>(ex: &(impl Executor + ?Sized), outbox: &mut Outbox<E>, corporation: i64, notice: Notice) -> Result<(), Error> {
    let allowed = active_members(ex, corporation).await?;
    let payload = encode_notice(&notice).map_err(|error| Error::Internal(producer_error(error)))?;
    let notice = GatewayNotice::new(target(corporation, true)?, &payload)
        .map_err(|error| Error::Internal(producer_error(error)))?
        .restrict_corporation(None, allowed);
    outbox.notify_gateway(notice);
    Ok(())
}
async fn terminal<E: Send>(ex: &(impl Executor + ?Sized), outbox: &mut Outbox<E>, project: &ProjectRow, notice: Notice, dissolving: bool) -> Result<(), Error> {
    if project.namespace == super::freelance::NAMESPACE {
        let status = match notice { Notice::Closed { .. } => "closed", Notice::Completed { .. } => "completed", Notice::Expired { .. } => "expired", _ => return Err(Error::Invalid) };
        return super::freelance::notices::terminal(ex, outbox, project, status).await;
    }
    let mut retained = participants::earned_actor_ids(ex, &project.id).await?;
    retained.sort_unstable();
    retained.dedup();
    let mut allowed = if dissolving { Vec::new() } else { active_members(ex, project.corporation_id).await?.to_vec() };
    allowed.extend_from_slice(&retained);
    allowed.sort_unstable();
    allowed.dedup();
    let payload = encode_notice(&notice).map_err(|error| Error::Internal(producer_error(error)))?;
    let public = GatewayNotice::new(target(project.corporation_id, true)?, &payload)
        .map_err(|error| Error::Internal(producer_error(error)))?
        .with_retained_characters(retained.into())
        .restrict_corporation(None, allowed.into());
    outbox.notify_gateway(public);
    Ok(())
}
pub(super) async fn created<E: Send>(ex: &(impl Executor + ?Sized), outbox: &mut Outbox<E>, goal: &GoalSnapshot) -> Result<(), Error> {
    public(ex, outbox, goal.corporation, Notice::Created { goal: goal.clone() }).await
}
pub(super) async fn deleted<E: Send>(ex: &(impl Executor + ?Sized), outbox: &mut Outbox<E>, project: &ProjectRow) -> Result<(), Error> {
    public(ex, outbox, project.corporation_id, Notice::Deleted { goal: uuid(&project.id)? }).await
}
pub(super) async fn closed<E: Send>(ex: &(impl Executor + ?Sized), outbox: &mut Outbox<E>, project: &ProjectRow, closer: i64) -> Result<(), Error> {
    terminal(ex, outbox, project, Notice::Closed { goal: uuid(&project.id)?, closer }, false).await
}
pub(super) async fn closed_dissolving<E: Send>(ex: &(impl Executor + ?Sized), outbox: &mut Outbox<E>, project: &ProjectRow, closer: i64) -> Result<(), Error> {
    terminal(ex, outbox, project, Notice::Closed { goal: uuid(&project.id)?, closer }, true).await
}
pub(super) async fn completed<E: Send>(ex: &(impl Executor + ?Sized), outbox: &mut Outbox<E>, project: &ProjectRow) -> Result<(), Error> {
    terminal(ex, outbox, project, Notice::Completed { goal: uuid(&project.id)? }, false).await
}
pub(super) async fn expired<E: Send>(ex: &(impl Executor + ?Sized), outbox: &mut Outbox<E>, project: &ProjectRow) -> Result<(), Error> {
    terminal(ex, outbox, project, Notice::Expired { goal: uuid(&project.id)? }, false).await
}
pub(super) async fn progressed<E: Send>(ex: &(impl Executor + ?Sized), outbox: &mut Outbox<E>, project: &ProjectRow, current_progress: u64) -> Result<(), Error> {
    if project.namespace == super::freelance::NAMESPACE { return super::freelance::notices::progressed(ex, outbox, project, current_progress).await; }
    public(ex, outbox, project.corporation_id, Notice::Progressed { goal: uuid(&project.id)?, current_progress }).await
}
pub(super) fn contributed<E>(outbox: &mut Outbox<E>, project: &ProjectRow, actor: i64, previous_personal: u64, current_personal: u64, at: i64) -> Result<(), Error> {
    if project.namespace == super::freelance::NAMESPACE { return super::freelance::notices::contributed(outbox, project, actor, current_personal); }
    let (seconds, nanos) = infinity_core::time::unix_parts_from_filetime(at);
    queue(outbox, target(actor, false)?, Notice::Contributed {
        timestamp: Timestamp { seconds, nanos }, contributor: actor, goal: uuid(&project.id)?,
        previous_progress: previous_personal, current_progress: current_personal,
    })
}
pub(super) fn redeemed<E>(outbox: &mut Outbox<E>, project: &ProjectRow, actor: i64, quantity: u64) -> Result<(), Error> {
    if project.namespace == super::freelance::NAMESPACE { return super::freelance::notices::redeemed(outbox, project, actor); }
    queue(outbox, target(actor, false)?, Notice::Redeemed { goal: uuid(&project.id)?, quantity })
}
