//! Existing cold Fit and live reconcile implementations for social skill capabilities.
//! No runner or state is introduced: cold reads use the current executor, and
//! the character refresh remains ordered in the real transaction outbox.
//! Reconcile is transaction-only: callers hold the complete captured resident
//! hull lock set outside the loaded-hold gates, never acquire it in this helper.
use std::sync::Arc;
use infinity_sde::Sde;
use infinity_service::call::CallError;
use infinity_social::skills::runtime::{SkillExecutor, SkillEffects, SkillEvents};
use infinity_storage::{Executor, dao::skills::{training::Skill, expert_systems::ExpertSystem}};
use crate::{db::{Db, transaction::CachedTransaction, outbox::Outbox}, services::{fit::Fit, effects::online::{self, OnlineChanged}}};

async fn load_character_dogma(ex: &(impl Executor + ?Sized), sde: &Arc<Sde>, owner: i64, at: i64,
    projected: Option<(&[Skill], &[ExpertSystem])>) -> Result<infinity_dogma::Evaluator, CallError> {
    let fit = match projected {
        Some((skills, installations)) => Fit::load_character_with_skills_at(ex, Arc::clone(sde), owner, at, skills, installations).await?,
        None => Fit::load_character_at(ex, Arc::clone(sde), owner, at).await?,
    };
    Ok(fit.dogma)
}
impl SkillExecutor for Db {
    async fn character_dogma(&self, sde: &Arc<Sde>, owner: i64, at: i64, projected: Option<(&[Skill], &[ExpertSystem])>) -> Result<infinity_dogma::Evaluator, CallError> {
        load_character_dogma(self, sde, owner, at, projected).await
    }
    async fn split_skill_stack(&self, sde: &Sde, item: &infinity_storage::dao::items::loading::Item, owner: i64) -> Result<i64, CallError> {
        crate::services::inventory::stacks::split_stack(self, sde, None, item, 1, owner, item.location_id, item.flag_id, true).await
    }
}
impl SkillExecutor for CachedTransaction<'_> {
    async fn character_dogma(&self, sde: &Arc<Sde>, owner: i64, at: i64, projected: Option<(&[Skill], &[ExpertSystem])>) -> Result<infinity_dogma::Evaluator, CallError> {
        load_character_dogma(self, sde, owner, at, projected).await
    }
    async fn split_skill_stack(&self, sde: &Sde, item: &infinity_storage::dao::items::loading::Item, owner: i64) -> Result<i64, CallError> {
        crate::services::inventory::stacks::split_stack(self, sde, None, item, 1, owner, item.location_id, item.flag_id, true).await
    }
}
impl<E: Send> SkillEvents for Outbox<E> {
    fn skill_trained(&mut self, history_id: i64, char_id: i64, type_id: i32, level: i32) {
        self.event_from(crate::db::outbox::SourceKey::new("SkillTrained", history_id), crate::lua::events::GameEvent::SkillTrained { char_id, type_id, level });
    }
    fn skill_injected(&mut self, history_id: i64, char_id: i64, type_id: i32, occurred_at: i64) {
        self.event_from(crate::db::outbox::SourceKey::new("SkillInjected", history_id), crate::lua::events::GameEvent::SkillInjected { char_id, type_id, occurred_at });
    }
    fn skill_training_started(&mut self, char_id: i64, type_id: i32, level: i32, occurred_at: i64) {
        let source = crate::db::outbox::SourceKey::canonical("SkillTrainingStarted", format_args!("{char_id}:{type_id}:{level}:{occurred_at}"), occurred_at);
        self.event_from(source, crate::lua::events::GameEvent::SkillTrainingStarted { char_id, type_id, level, occurred_at });
    }
    fn skill_state_changed(&mut self, char_id: i64) { self.event(crate::lua::events::GameEvent::SkillStateChanged { char_id }); }
}
impl<E: From<OnlineChanged> + Send> SkillEffects for Outbox<E> {
    type Fences = online::OnlineFences;
    fn brain_refresh(&mut self, owner: i64) { self.notify_pilot(owner, crate::client::BRAIN_REFRESH, vec![]); }
    async fn reconcile(&mut self, ex: &(impl Executor + ?Sized), sde: &Arc<Sde>, fences: &Self::Fences, owner: i64, at: i64) -> Result<(), CallError> {
        let inputs = online::reconcile_owner(ex, sde, self, fences, owner, at).await?;
        // This follows every reconcile operation and precedes display notices,
        // including empty fits, unchanged remaps and owned drone refreshes.
        self.operation(OnlineChanged::Character { owner, fences: fences.clone(), inputs }.into());
        Ok(())
    }
}
