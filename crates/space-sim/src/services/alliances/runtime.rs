//! Real sovereignty hooks used by the canonical alliance business transaction.
//! Delegates to the existing Outbox and governance implementation without copying admission state.
use crate::{db::outbox::Outbox, services::sovereignty};
use infinity_social::alliances::runtime::AllianceEffects;
use infinity_storage::Executor;
use infinity_service::call::CallError;
impl<E: Send> AllianceEffects for Outbox<E> {
    type Admitted = sovereignty::governance::AdmittedAllianceChange;
    async fn apply_alliance_change(&mut self, ex: &(impl Executor + ?Sized), corp: i64, now: i64, admitted: &Self::Admitted) -> Result<(), CallError> {
        sovereignty::governance::apply(ex, self, corp, now, admitted).await
    }
    async fn close_empty_alliance(&mut self, ex: &(impl Executor + ?Sized), alliance: i64) -> Result<(), CallError> {
        sovereignty::governance::close_empty(ex, self, alliance).await
    }
}
