//! QA achievement adjustments for achievement_system request_messenger.py.
//! Uses the immutable Sde catalogue and game.achievement_* through the shared
//! state transitions: completion earns normal milestones, scores and reward
//! entitlements, but never delivers assets. Reset keeps permanent claims and
//! progress receipts and establishes a persistent cutoff for earlier facts.
//! These operations affect only the authenticated character; they do not bridge
//! legacy achievements, roll back awarded assets or emit legacy reset notices.

use infinity_content::achievements::ProgressMode;
use infinity_service::identity::Identity;
use infinity_storage::dao::{achievements as dao, accounts::authentication, characters::selection};

use crate::{
    db::{Db, Transaction, outbox::{Outbox, dispatch_world}},
    space::World,
};
use super::{AdminCommand, AdminProgress, Checklist, Error, Uuid, state};

/// The gateway first checks the trusted online QA role. The transaction checks
/// the actual account role and ownership before taking any administrative action.
pub(crate) async fn apply(
    db: &Db,
    world: &World,
    identity: &Identity,
    user: i64,
    command: AdminCommand,
) -> Result<(), Error> {
    let character = identity.char_id;
    if character <= 0 { return Err(Error::Forbidden); }
    let sde = std::sync::Arc::clone(world.sde());
    let at = infinity_core::time::filetime_now();
    db.transaction(
        move |tx, outbox: &mut Outbox| {
            let sde = sde.clone();
            let command = command.clone();
            Box::pin(async move {
                if authentication::role(tx, user).await?
                    .is_none_or(|role| role & infinity_core::consts::ROLE_QA == 0)
                {
                    return Err(Error::Forbidden);
                }
                // This shared lock also locks the character row, in the same
                // order as progress application and reward claims.
                dao::lock(tx, character).await?;
                if !selection::owns(tx, character, user).await? {
                    return Err(Error::Forbidden);
                }
                match command {
                    AdminCommand::ResetAll => {
                        state::reset_in(tx, outbox, &sde, character, None, at).await
                    }
                    AdminCommand::Reset(achievement) => {
                        state::reset_in(tx, outbox, &sde, character, Some(achievement), at).await
                    }
                    AdminCommand::Complete(achievement) => {
                        let progress = completion_progress(tx, &sde, character, &achievement).await?;
                        state::apply_in(tx, outbox, &sde, character, achievement, progress, at).await
                    }
                    AdminCommand::AddProgress { achievement, progress } => {
                        state::apply_in(tx, outbox, &sde, character, achievement, progress, at).await
                    }
                }
            })
        },
        |value, outbox| async move {
            dispatch_world(value, outbox, world)
                .map_err(|error| Error::Internal(anyhow::anyhow!("achievement notice dispatch: {error:?}")))
        },
    ).await
}

/// Complete supplies only the missing progress to the ordinary transition.
/// SET members are allocated by that transition's persistent QA sequence, never
/// disguised as natural object identifiers or derived from untrusted inputs.
async fn completion_progress(
    tx: &Transaction<'_>,
    sde: &infinity_sde::Sde,
    character: i64,
    achievement: &Uuid,
) -> Result<AdminProgress, Error> {
    let definition = sde.achievements.achievement(achievement).ok_or(Error::NotFound)?;
    let target = definition.milestones.last().ok_or(Error::Conflict)?.target;
    match &definition.mode {
        ProgressMode::Cumulative => {
            let current = dao::state(tx, character, achievement).await?.map_or(0, |state| state.value);
            Ok(AdminProgress::Cumulative(target.saturating_sub(current)))
        }
        ProgressMode::Checklist { target_parameter } => {
            let parameter = definition.parameters.iter()
                .find(|parameter| parameter.key == *target_parameter)
                .ok_or(Error::Conflict)?;
            let mut members = Checklist::new();
            for matcher in &parameter.matchers {
                members.entry(matcher.value_type.to_owned()).or_default()
                    .extend(matcher.values.iter().map(|value| (*value).to_owned()));
            }
            Ok(AdminProgress::Checklist(members))
        }
        ProgressMode::Set { .. } => {
            let current = u64::try_from(dao::members(tx, character, achievement).await?.len())
                .map_err(|_| Error::Conflict)?;
            Ok(AdminProgress::Set(target.saturating_sub(current)))
        }
    }
}
