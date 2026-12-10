//! Research-agent contracts, lazy RP settlement and atomic datacore exchange.
//! Mirrors browserResearch.py, journal.py and agents.py; uses game.research_agents,
//! trained skills, standings, wallet journal and canonical mission inventory custody.
//! The caller supplies a clock, sampled once after transaction locks; no polling or recovery worker exists.
//! Old persisted rates earn points until the next observation, when current skills and
//! effective standings reprice future accrual. Expert grants do not satisfy trained skills.
use super::{Agent, inventory::MissionInventory};
use crate::{skills::runtime::SkillExecutor, standings::bonuses};
use infinity_core::{consts::{FILETIME_DAY, wallets::REF_DATACORE_FEE}, isk::{AmountError, IskAmount}, messages::research as texts};
use infinity_economy::wallets::{self, WalletEvents, ownership::FinancialOwner};
use infinity_service::{call::{CallError, db_err, notify_error}, outbox::Notifications};
use infinity_storage::{Executor, transaction::TransactionContext, dao::{missions::research as dao, skills::training::{self, Skill}, characters::selection::lock_character, wallets::journal::Entry}};
use infinity_sde::Sde;
use marshal::Value;
use std::{future::Future, sync::Arc};

/// Client inventorycommon.const.typeResearchProjectManagement.
pub const TYPE_RESEARCH_PROJECT_MANAGEMENT: i32 = 12179;
/// Client appConst.agentTypeResearchAgent.
const AGENT_TYPE_RESEARCH: i64 = 4;
/// Client eveCfg research standing requirement offsets.
const REJECTION_STANDING: f64 = -2.0;
const CORPORATION_MARGIN: f64 = 2.0;
/// Research rate design: effective standing contributes one percent per point.
const STANDING_RATE_DIVISOR: f64 = 100.0;

/// Client eveCfg research admission: m = (level - 1) * 2 - 1, including level one.
const STANDING_PER_LEVEL: f64 = 2.0;
pub struct Project {
    pub agent_id: i64,
    pub skill_type_id: i32,
    pub points: f64,
    pub points_per_day: f64,
    pub started_at: i64,
}
pub struct Field {
    pub skill_type_id: i32,
    pub trained_level: i32,
    pub points_per_day: f64,
}
fn trained(skills: &[Skill], id: i32) -> i32 {
    skills.iter().find(|s| s.type_id == id).map_or(0, |s| s.level)
}
fn allowed(level: i64, values: [f64; 3]) -> bool {
    let minimum = values.into_iter().fold(f64::INFINITY, f64::min);
    let maximum = values.into_iter().fold(f64::NEG_INFINITY, f64::max);
    let required = (level - 1) as f64 * STANDING_PER_LEVEL - 1.0;
    minimum > REJECTION_STANDING && maximum >= required && values[1] >= required - CORPORATION_MARGIN
}
fn rate(level: i64, skill: i32, values: [f64; 3]) -> f64 {
    let best = bonuses::best(values);
    (1.0 + best.clamp(-10.0, 10.0) / STANDING_RATE_DIVISOR) * (level as f64 + f64::from(skill)).powi(2)
}
fn points(row: &dao::Research, now: i64) -> f64 {
    row.accrued_points + row.points_per_day * (now - row.updated_at).max(0) as f64 / FILETIME_DAY as f64
}
/// RP-only limit; ISK affordability remains authoritative in the wallet debit.
pub fn affordable(points: f64) -> i64 {
    (points / infinity_config::game().missions.research_rp_per_datacore).floor() as i64
}
fn offered(sde: &Sde, agent: &Agent, skill: i32) -> bool {
    agent.type_id == AGENT_TYPE_RESEARCH && sde.missions.research.skills(agent.id).contains(&skill)
        && sde.missions.research.datacore(skill).is_some()
}
pub async fn access_refusal(db: &(impl Executor + ?Sized), fit: &infinity_dogma::Evaluator, me: i64, agent: &Agent) -> Result<Option<String>, CallError> {
    if agent.type_id != AGENT_TYPE_RESEARCH { return Ok(Some(texts::NOT_RESEARCH_AGENT.into())); }
    let values = bonuses::triple(db, fit, me, agent.id, agent.corp_id, agent.faction_id).await?;
    Ok((!allowed(agent.level, values)).then(|| texts::STANDING_REQUIRED.into()))
}
fn changed(outbox: &mut (impl Notifications + ?Sized), action: &str) {
    // journal.py extends research rows on partial refresh; None forces full invalidation.
    outbox.notify_client("OnAgentMissionChange", vec![Value::str(action), Value::None]);
}
async fn settle(ex: &(impl Executor + ?Sized), fit: &infinity_dogma::Evaluator, me: i64, agent: &Agent, skills: &[Skill], row: dao::Research, now: i64) -> Result<Project, CallError> {
    let balance = points(&row, now);
    let values = bonuses::triple(ex, fit, me, agent.id, agent.corp_id, agent.faction_id).await?;
    let latest = rate(agent.level, trained(skills, row.skill_type_id), values);
    if latest != row.points_per_day {
        dao::settle(ex, me, agent.id, balance, latest, now.max(row.updated_at)).await.map_err(db_err)?;
    }
    Ok(Project { agent_id: row.agent_id, skill_type_id: row.skill_type_id, points: balance, points_per_day: latest, started_at: row.started_at })
}

/// Resolve agents in the runtime once and pass their shared business descriptors.
/// A character lock keeps current skills, point anchors and rate refresh mutually consistent.
pub async fn list<C>(db: &C, sde: &Arc<Sde>, me: i64, agents: &[Agent], now: impl Fn() -> i64 + Clone + Send + Sync + 'static) -> Result<Vec<Project>, CallError>
where C: TransactionContext<()>, for<'tx> C::Tx<'tx>: SkillExecutor {
    let agents: Arc<[Agent]> = agents.into();
    db.transaction(|tx, _| {
        let (sde, agents) = (sde.clone(), agents.clone());
        let clock = now.clone();
        Box::pin(async move {
        lock_character(tx, me).await.map_err(db_err)?;
        let now = clock();
        let rows = dao::list(tx, me).await.map_err(db_err)?;
        if rows.is_empty() { return Ok(Vec::new()); }
        let skills = training::current(tx, me).await.map_err(db_err)?;
        let fit = tx.character_dogma(&sde, me, now, None).await?;
        let mut projects = Vec::new();
        for row in rows {
            if let Some(agent) = agents.iter().find(|agent| agent.id == row.agent_id) {
                projects.push(settle(tx, &fit, me, agent, &skills, row, now).await?);
            }
        }
        Ok(projects)
    }) }, |result, ()| async move { Ok(result) }).await
}
pub async fn view<C>(db: &C, sde: &Arc<Sde>, me: i64, agent: &Agent, now: impl Fn() -> i64 + Clone + Send + Sync + 'static) -> Result<Option<Project>, CallError>
where C: TransactionContext<()>, for<'tx> C::Tx<'tx>: SkillExecutor {
    Ok(list(db, sde, me, std::slice::from_ref(agent), now).await?.pop())
}
pub async fn fields<C>(db: &C, sde: &Arc<Sde>, me: i64, agent: &Agent, now: impl Fn() -> i64 + Clone + Send + Sync + 'static) -> Result<Vec<Field>, CallError>
where C: TransactionContext<()>, for<'tx> C::Tx<'tx>: SkillExecutor {
    let agent = *agent;
    db.transaction(|tx, _| {
        let sde = sde.clone();
        let clock = now.clone();
        Box::pin(async move {
        lock_character(tx, me).await.map_err(db_err)?;
        let now = clock();
        let skills = training::current(tx, me).await.map_err(db_err)?;
        let fit = tx.character_dogma(&sde, me, now, None).await?;
        let values = bonuses::triple(tx, &fit, me, agent.id, agent.corp_id, agent.faction_id).await?;
        Ok(sde.missions.research.skills(agent.id).iter().copied().map(|skill_type_id| {
            let trained_level = trained(&skills, skill_type_id);
            Field { skill_type_id, trained_level, points_per_day: rate(agent.level, trained_level, values) }
        }).collect())
    }) }, |result, ()| async move { Ok(result) }).await
}

pub async fn start<C, O, D, DFut>(db: &C, sde: &Arc<Sde>, me: i64, agent: &Agent, skill: i32, now: impl Fn() -> i64 + Clone + Send + Sync + 'static, dispatch: D) -> Result<(), CallError>
where C: TransactionContext<O>, for<'tx> C::Tx<'tx>: SkillExecutor,
    O: Default + Notifications, D: FnOnce((), O) -> DFut + Send,
    DFut: Future<Output = Result<(), CallError>> + Send {
    if !offered(sde, agent, skill) { return Err(notify_error(texts::NOT_RESEARCH_AGENT)); }
    let agent = *agent;
    db.transaction(|tx, outbox: &mut O| {
        let sde = sde.clone();
        let clock = now.clone();
        Box::pin(async move {
        lock_character(tx, me).await.map_err(db_err)?;
        let now = clock();
        let skills = training::current(tx, me).await.map_err(db_err)?;
        let level = trained(&skills, skill);
        if i64::from(level) < agent.level { return Err(notify_error(texts::SKILL_REQUIRED)); }
        let fit = tx.character_dogma(&sde, me, now, None).await?;
        let values = bonuses::triple(tx, &fit, me, agent.id, agent.corp_id, agent.faction_id).await?;
        if !allowed(agent.level, values) { return Err(notify_error(texts::STANDING_REQUIRED)); }
        let existing = dao::list(tx, me).await.map_err(db_err)?;
        if existing.iter().any(|row| row.agent_id == agent.id) { return Err(notify_error(texts::DUPLICATE)); }
        if existing.len() as i64 >= 1 + i64::from(trained(&skills, TYPE_RESEARCH_PROJECT_MANAGEMENT)) { return Err(notify_error(texts::SLOTS_FULL)); }
        if !dao::insert(tx, me, agent.id, skill, now, rate(agent.level, level, values)).await.map_err(db_err)? { return Err(notify_error(texts::DUPLICATE)); }
        changed(outbox, "research_started");
        Ok(())
    }) }, dispatch).await
}
/// Runtime invokes only after the player's explicit YES confirmation.
pub async fn cancel<C, O, D, DFut>(db: &C, me: i64, agent: &Agent, dispatch: D) -> Result<(), CallError>
where C: TransactionContext<O>, O: Default + Notifications,
    D: FnOnce((), O) -> DFut + Send, DFut: Future<Output = Result<(), CallError>> + Send {
    let agent = *agent;
    db.transaction(|tx, outbox: &mut O| Box::pin(async move {
        lock_character(tx, me).await.map_err(db_err)?;
        if !dao::remove(tx, me, agent.id).await.map_err(db_err)? { return Err(notify_error(texts::NO_PROJECT)); }
        changed(outbox, "quit");
        Ok(())
    }), dispatch).await
}

pub async fn buy<C, O, D, DFut>(db: &C, sde: &Arc<Sde>, me: i64, agent: &Agent, count: i64, now: impl Fn() -> i64 + Clone + Send + Sync + 'static, dispatch: D) -> Result<f64, CallError>
where C: TransactionContext<O>, for<'tx> C::Tx<'tx>: SkillExecutor,
    O: Default + MissionInventory + WalletEvents,
    D: FnOnce(f64, O) -> DFut + Send, DFut: Future<Output = Result<f64, CallError>> + Send {
    if count <= 0 { return Err(notify_error(texts::INVALID_ACTION)); }
    let policy = &infinity_config::game().missions;
    let cost_rp = count as f64 * policy.research_rp_per_datacore;
    let fee = IskAmount::from_whole_isk(i128::from(policy.research_fee_isk_per_datacore)).and_then(|fee| fee.checked_mul(count)).ok_or(AmountError)?;
    let _economy = infinity_economy::market::lock().await;
    let agent = *agent;
    db.transaction(|tx, outbox: &mut O| {
        let sde = sde.clone();
        let clock = now.clone();
        Box::pin(async move {
        lock_character(tx, me).await.map_err(db_err)?;
        let row = dao::get_locked(tx, me, agent.id).await.map_err(db_err)?.ok_or_else(|| notify_error(texts::NO_PROJECT))?;
        let now = clock();
        if !offered(&sde, &agent, row.skill_type_id) { return Err(notify_error(texts::NOT_RESEARCH_AGENT)); }
        let datacore = sde.missions.research.datacore(row.skill_type_id).ok_or_else(|| notify_error(texts::NOT_RESEARCH_AGENT))?;
        let stamp = now.max(row.updated_at);
        let current = points(&row, now);
        if !cost_rp.is_finite() || current < cost_rp { return Err(notify_error(texts::INSUFFICIENT_RP)); }
        let skills = training::current(tx, me).await.map_err(db_err)?;
        let fit = tx.character_dogma(&sde, me, now, None).await?;
        let values = bonuses::triple(tx, &fit, me, agent.id, agent.corp_id, agent.faction_id).await?;
        let remaining = current - cost_rp;
        dao::settle(tx, me, agent.id, remaining, rate(agent.level, trained(&skills, row.skill_type_id), values), stamp).await.map_err(db_err)?;
        let entry = Entry { actor_id: me, entry_type_id: REF_DATACORE_FEE, owner_id1: me, owner_id2: agent.corp_id,
            reference_id: agent.id, created_at: now, description: "", market_transaction_id: None, order_id: None, side: 0 };
        wallets::journal::debit(tx, outbox, FinancialOwner::cash(me), fee, &entry).await?;
        outbox.deposit(tx, &sde, me, agent.station_id, datacore, count).await?;
        let balance = wallets::balance(tx, me).await?.client_isk(infinity_core::isk::personal_client_cap());
        outbox.notify_client("OnDatacoreBought", vec![Value::Int(me), Value::Int(agent.id), Value::Float(balance)]);
        changed(outbox, "research_update_ppd");
        Ok(remaining)
    }) }, dispatch).await
}

#[cfg(test)]
mod tests;
