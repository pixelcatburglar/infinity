//! Direct durable-progress adapter for committed skill-state events.
//! Reconciliation writes use the canonical social owner in the caller's transaction.
use crate::{db::outbox::Outbox, lua::events::GameEvent, progress::{ApplyError, DurableRegistration, EventEnvelope}};
use infinity_storage::transaction::TxFuture;
use infinity_service::call::CallError;
use infinity_sde::Sde;

pub fn registration() -> DurableRegistration {
    DurableRegistration { consumer_key: "personal-skill-plan-milestones", kinds: &["SkillTrained", "SkillStateChanged"], mode: crate::progress::DeliveryMode::Direct(handler) }
}
fn handler<'a, 'tx>(tx: &'a crate::db::Transaction<'tx>, _: &'a mut Outbox, sde: &'a Sde, event: &'a EventEnvelope) -> TxFuture<'a, (), ApplyError> {
    Box::pin(async move {
        let character = match &event.event { GameEvent::SkillTrained { char_id, .. } | GameEvent::SkillStateChanged { char_id } => *char_id, _ => return Err(ApplyError::Permanent(CallError::Internal(anyhow::anyhow!("unexpected skill plan event")))) };
        infinity_social::skill_plans::progress::reconcile_tx(tx, sde, character, None).await.map_err(ApplyError::Call)
    })
}
