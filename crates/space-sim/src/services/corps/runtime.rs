//! Live sovereignty effects for corporation business transactions.
//! Uses the server sovereignty projection and the original outbox; no business state is
//! retained here and publication remains owned by the managed transaction runner.
use infinity_social::corps::runtime::GovernanceEffects;
use infinity_storage::Executor;
use infinity_service::call::CallError;
use crate::db::outbox::Outbox;

impl<X: Send> GovernanceEffects for Outbox<X> {
    fn corporation_joined(&mut self, source_id: i64, char_id: i64, corporation_id: i64, occurred_at: i64) {
        let source = crate::db::outbox::SourceKey::canonical("CorporationJoined", format_args!("{corporation_id}:{char_id}:{source_id}"), source_id);
        self.event_from(source, crate::lua::events::GameEvent::CorporationJoined { char_id, corporation_id, occurred_at });
    }
    async fn invalidate_sources(&mut self, ex: &(impl Executor + ?Sized), characters: &[i64]) -> Result<(), CallError> {
        crate::services::sovereignty::invalidate_sources(ex, self, characters).await
    }
}
