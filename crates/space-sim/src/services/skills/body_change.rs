//! Real cold Fit projection for station clone/body custody transitions.
//! Social supplies the canonical read-only skill/augmentation timeline from
//! game.skills, game.skill_queue and brain/expert rows; Fit stays runtime-owned.
//! Already removed historical brain rows cannot be reconstructed.
use infinity_social::skills::timeline;
use infinity_service::call::CallError;
use infinity_social::skills::runtime::SkillExecutor;
use infinity_sde::Sde;
use std::sync::Arc;
/// Project effective character dogma without mutating the skill timeline.
/// The caller holds the character lock and supplies a consistent transaction.
pub(in crate::services) async fn projected_fit_tx(ex: &(impl SkillExecutor + ?Sized), sde: &Arc<Sde>, owner: i64, now: i64) -> Result<crate::services::fit::Fit, CallError> {
    let plan = timeline::plan_tx(ex, sde, owner, now).await?;
    crate::services::fit::Fit::load_character_with_skills_at(ex, Arc::clone(sde), owner, now, &plan.skills, &plan.initial_installations).await
}

#[cfg(all(test, feature = "tests-skills"))] mod tests;
