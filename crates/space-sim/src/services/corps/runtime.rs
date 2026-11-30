//! Live sovereignty effects for corporation business transactions.
//! Uses the server sovereignty projection and the original outbox; no business state is
//! retained here and publication remains owned by the managed transaction runner.
use infinity_social::corps::runtime::GovernanceEffects;
use infinity_storage::Executor;
use infinity_service::call::CallError;
use crate::db::outbox::Outbox;

impl<X: Send> GovernanceEffects for Outbox<X> {
    async fn invalidate_sources(&mut self, ex: &(impl Executor + ?Sized), characters: &[i64]) -> Result<(), CallError> {
        crate::services::sovereignty::invalidate_sources(ex, self, characters).await
    }
}
