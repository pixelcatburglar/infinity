//! Personal and corporation skill plans and viewer-specific milestones.
//! Mirrors the public skill-plan gateway and client validation using game skill-plan tables.
//! Delete, field and requirement writes share one post-validation transaction: personal rows
//! lock the character, corporation rows authorize the current member and publish one notice.
//! Plan creation keeps its own quotas and category checks, and active-plan selection stays local.
//! Completion notifications are not provided here.
pub mod personal;
pub mod milestones;
pub mod corporation;
pub mod publication;
pub mod runtime;

use std::sync::Arc;
use infinity_storage::{dao::skills::{plans::{self, Owner}}, transaction::TransactionContext, Executor};
use runtime::{PlanDatabase, PlanRuntime, PlanOutbox};

use infinity_core::consts::UUID_LEN;
fn valid_id(id: &[u8]) -> bool { id.len() == UUID_LEN && id.iter().any(|byte| *byte != 0) }

#[derive(Debug)]
pub enum Error {
    Invalid,
    Missing,
    Precondition,
    Internal(infinity_service::call::CallError),
}

impl From<infinity_storage::Error> for Error {
    fn from(error: infinity_storage::Error) -> Self { Self::Internal(infinity_service::call::db_err(error)) }
}
impl From<infinity_service::call::CallError> for Error {
    fn from(error: infinity_service::call::CallError) -> Self {
        match error {
            infinity_service::call::CallError::User { .. } => Self::Precondition,
            error => Self::Internal(error),
        }
    }
}
impl infinity_storage::transaction::TransactionError for Error {
    fn is_retryable_transaction(&self) -> bool {
        match self {
            Self::Internal(error) => infinity_storage::transaction::TransactionError::is_retryable_transaction(error),
            _ => false,
        }
    }
}

/// The three guarded plan writes sharing owner, row lock and publication order.
/// Field and requirement payloads stay in the `Arc` the caller already built.
enum PlanMutation {
    Delete,
    Field { field: plans::Field, value: Arc<str> },
    Requirements(Arc<(Vec<i32>, Vec<i32>)>),
}

async fn apply(tx: &(impl Executor + ?Sized), id: &[u8], owner: Owner, mutation: &PlanMutation) -> Result<u64, Error> {
    plans::lock(tx, id).await?;
    Ok(match mutation {
        PlanMutation::Delete => plans::delete(tx, owner, id).await?,
        PlanMutation::Field { field, value } => plans::set_field(tx, owner, id, *field, value).await?,
        PlanMutation::Requirements(requirements) => plans::set_requirements(tx, owner, id, &requirements.0, &requirements.1).await?,
    })
}

fn prepare(mutation: &PlanMutation) -> PlanMutation { match mutation { PlanMutation::Delete => PlanMutation::Delete, PlanMutation::Field { field, value } => PlanMutation::Field { field: *field, value: Arc::clone(value) }, PlanMutation::Requirements(requirements) => PlanMutation::Requirements(Arc::clone(requirements)) } }

async fn change_personal<C: PlanDatabase>(db: &C, character: i64, id: [u8; UUID_LEN], mutation: PlanMutation) -> Result<(), Error> {
    db.transaction(|tx, _: &mut C::Outbox| {
        let mutation = prepare(&mutation);
        Box::pin(async move {
            infinity_storage::dao::characters::selection::lock_character(tx, character).await?;
            if apply(tx, &id, Owner::Character(character), &mutation).await? != 1 { return Err(Error::Missing); }
            Ok(())
        })
    }, |value, _| std::future::ready(Ok(value))).await
}

async fn change_corporation<R: PlanRuntime>(db: &R::Database, character: i64, id: [u8; UUID_LEN], mutation: PlanMutation, corporation: i64, world: &R, notice: Arc<publication::Notice<<<R::Database as PlanDatabase>::Outbox as PlanOutbox>::Notice>>) -> Result<(), Error> {
    let _gate = world.corporation_publication(corporation).await;
    db.transaction(|tx, outbox: &mut <R::Database as PlanDatabase>::Outbox| {
        let notice = Arc::clone(&notice);
        let mutation = prepare(&mutation);
        Box::pin(async move {
            corporation::authorize_edit(tx, character, corporation).await?;
            if apply(tx, &id, Owner::Corporation(corporation), &mutation).await? != 1 { return Err(Error::Missing); }
            publication::publish(tx, outbox, corporation, notice.as_ref()).await
        })
    }, |value, outbox| std::future::ready(world.dispatch(value, outbox).map_err(Error::from))).await
}
pub mod progress;
pub mod recovery;
pub mod validation;
