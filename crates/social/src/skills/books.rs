//! Atomic book injection and start-training for `skillsvc.py` and `dogmaIM`.
//! Plain injection learns an accessible published skill at level zero without prerequisites;
//! start-training then delegates prerequisite validation to the shared skill queue.
//! Uses startup SDE types and game items, skills, history and queue; clone-grade restrictions
//! and other client training-policy checks not represented by the shared queue are unsupported.
use super::{learning, trading::{consume, refusal, source}, training}; use infinity_service::call::{db_err, CallError};
use infinity_core::{consts::CATEGORY_SKILL, messages};
use infinity_storage::dao::skills::training as skill_dao; use infinity_service::call::user_error;
use super::runtime::{SkillExecutor, SkillEffects};
use infinity_sde::Sde;
use marshal::Value;
use std::{collections::{BTreeSet, HashMap}, sync::Arc};

/// Returns whether any consumed book occupied a recurring cargo hold.
pub async fn inject_tx<O: SkillEffects>(tx: &(impl SkillExecutor + ?Sized), outbox: &mut O, sde: &Arc<Sde>, fences: &O::Fences, char_id: i64, ship: Option<i64>, ids: &[i64], now: i64, start: Option<i64>) -> Result<bool, CallError> {
    let progress = learning::begin_tx(tx, outbox, sde, char_id, now).await?;
    let known: HashMap<_, _> = skill_dao::current(tx, char_id).await.map_err(db_err)?.into_iter().map(|s| (s.type_id, s.level)).collect();
    let mut types = BTreeSet::new();
    let mut items = Vec::new();
    for &id in ids {
        let item = source(tx, sde, char_id, ship, id, false).await?;
        if start.is_some_and(|location| location != item.location_id) { return Err(refusal()); }
        let data = sde.types.get(item.type_id).ok_or_else(refusal)?;
        if data.category_id != Some(CATEGORY_SKILL) || data.published != Some(true) {
            return Err(user_error(messages::MSG_ITEM_NOT_A_SKILL, vec![("skillName".into(), Value::Int(i64::from(item.type_id)))]));
        }
        if known.contains_key(&item.type_id) || !types.insert(item.type_id) { return Err(refusal()); }
        items.push(item);
    }
    let cargo_changed = items.iter().any(|item| infinity_service::inventory::is_cycle_cargo_flag(item.flag_id));
    for item in items {
        consume(tx, outbox, item, 1).await?;
    }
    learning::learn_tx(tx, outbox, char_id, &types, now).await?;
    let changed: Vec<_> = types.into_iter().collect();
    if start.is_some() {
        let type_id = *changed.first().ok_or_else(refusal)?;
        training::save_queue_tx(tx, outbox, sde, fences, char_id, vec![(0, i64::from(type_id), 1)], true, true, now, progress, &changed).await?;
    } else {
        super::completion::finish_tx(tx, outbox, sde, fences, char_id, now, &progress, &changed).await?;
    }
    Ok(cargo_changed)
}


