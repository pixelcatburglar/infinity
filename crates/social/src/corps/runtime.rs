//! Organization transaction effects supplied by the real upper outbox.
//! Sovereignty projections stay with their live runtime owner; these capabilities do not
//! create a second queue or runner and preserve enqueue order inside the transaction.
use infinity_storage::Executor;
use infinity_service::{call::CallError, outbox::Notifications};
use std::future::Future;

pub trait GovernanceEffects: Notifications {
    fn corporation_joined(&mut self, source_id: i64, owner: i64, corporation_id: i64, occurred_at: i64);
    fn invalidate_sources(&mut self, ex: &(impl Executor + ?Sized), characters: &[i64]) -> impl Future<Output = Result<(), CallError>> + Send;
}
