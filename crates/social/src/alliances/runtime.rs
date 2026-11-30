//! Concrete sovereignty effects queued through the caller's existing transaction outbox.
//! Admission tokens are issued by the live runtime; no parallel state or runner is stored here.
use infinity_storage::Executor;
use infinity_service::call::CallError;
use crate::corps::runtime::GovernanceEffects;
use std::future::Future;

pub trait AllianceEffects: GovernanceEffects {
    type Admitted: Send + Sync;
    fn apply_alliance_change(&mut self, ex: &(impl Executor + ?Sized), corp: i64, now: i64, admitted: &Self::Admitted) -> impl Future<Output = Result<(), CallError>> + Send;
    fn close_empty_alliance(&mut self, ex: &(impl Executor + ?Sized), alliance: i64) -> impl Future<Output = Result<(), CallError>> + Send;
}
