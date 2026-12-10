//! Shared transactional skill learning for the client skillsvc.py skill flow.
//! Uses game.characters, game.skills, game.skill_history and game.skill_queue
//! with startup SDE data. Purchase and book policy are not handled here.
use super::{completion, trading::refusal, training}; use infinity_service::call::{db_err, CallError};
use infinity_storage::{dao::skills::{history, trading, training as skill_dao}, Executor};
use super::runtime::{SkillExecutor, SkillEffects};
use infinity_sde::Sde;
use std::{collections::BTreeSet, sync::Arc};

pub async fn begin_tx(tx: &(impl SkillExecutor + ?Sized), outbox: &mut impl SkillEffects, sde: &Arc<Sde>, char_id: i64, now: i64) -> Result<completion::AdvanceResult, CallError> {
    infinity_storage::dao::characters::selection::lock_character(tx, char_id).await.map_err(db_err)?;
    let progress = completion::advance_tx(tx, outbox, sde, char_id, now).await?;
    let accrued = training::in_training_sp(tx, char_id, now).await?;
    skill_dao::write_skills(tx, char_id, &training::plan_skills(&[], accrued)).await.map_err(db_err)?;
    Ok(progress)
}

pub async fn learn_tx(tx: &(impl Executor + ?Sized), outbox: &mut impl super::runtime::SkillEvents, char_id: i64, types: &BTreeSet<i32>, now: i64) -> Result<(), CallError> {
    for &type_id in types {
        if !trading::learn(tx, char_id, type_id).await.map_err(db_err)? { return Err(refusal()); }
        let history_id = history::append(tx, char_id, type_id, super::history::INJECTED, 0, now).await.map_err(db_err)?;
        outbox.skill_injected(history_id, char_id, type_id, now);
    }
    Ok(())
}
