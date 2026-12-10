//! Real cold-fitting and ordered-effect capabilities used by skill business.
//! Implementations belong to the runtime's existing executors and outbox; these
//! contracts neither open a transaction nor own actor or delivery state.
use std::{collections::HashMap, future::Future, sync::Arc};
use infinity_dogma::Key;
use infinity_sde::Sde;
use infinity_service::{call::CallError, outbox::Notifications};
use infinity_storage::{Executor, dao::skills::{training::Skill, expert_systems::ExpertSystem}};

pub trait SkillExecutor: Executor {
    fn character_dogma(&self, sde: &Arc<Sde>, owner: i64, at: i64,
        projected: Option<(&[Skill], &[ExpertSystem])>)
        -> impl Future<Output = Result<infinity_dogma::Evaluator, CallError>> + Send;
    fn split_skill_stack(&self, sde: &Sde, item: &infinity_storage::dao::items::loading::Item, owner: i64)
        -> impl Future<Output = Result<i64, CallError>> + Send;
}

pub async fn attributes(ex: &(impl SkillExecutor + ?Sized), sde: &Arc<Sde>, owner: i64, at: i64,
    projected: Option<(&[Skill], &[ExpertSystem])>) -> Result<HashMap<i64, f64>, CallError> {
    let dogma = ex.character_dogma(sde, owner, at, projected).await?;
    Ok(infinity_core::consts::dogma::CHAR_ATTRIBUTES.into_iter().map(|id| (id, dogma.value(Key::Char, id as i32))).collect())
}

pub trait SkillEvents: Notifications {
    fn skill_trained(&mut self, history_id: i64, owner: i64, type_id: i32, level: i32);
    fn skill_injected(&mut self, history_id: i64, owner: i64, type_id: i32, occurred_at: i64);
    fn skill_training_started(&mut self, owner: i64, type_id: i32, level: i32, occurred_at: i64);
    fn skill_state_changed(&mut self, owner: i64);
}

pub trait SkillEffects: SkillEvents {
    type Fences: Sync;
    fn brain_refresh(&mut self, owner: i64);
    fn reconcile(&mut self, ex: &(impl Executor + ?Sized), sde: &Arc<Sde>, fences: &Self::Fences,
        owner: i64, at: i64) -> impl Future<Output = Result<(), CallError>> + Send;
}
