//! Mission state, offers, rewards and arc mechanics; completion commits before dispatching
//! effects. The client renders dungeon objectives in
//! `agentinteraction/objectivesteps.py:103-104,123-125,137-142`.
//! Mission and dungeon candidates, messages and placement use the shared SDE.
//! Mission, character, item, loyalty and standing state is
//! stored in the game database; site simulation is separate.
//! Basic mission rewards and placement are operator policy, not a client-provided generator;
//! complete live-server mission layouts and mechanics are not reproduced.
//! Committed mission offers, completions and reward wallet changes queue authoritative events.
//! Completion snapshots the issuing agent; only a final epic step emits an arc
//! completion, retaining the arc's own optional faction from the startup projection.
//! Every mission ending (completion, decline or quit) journals its standing
//! change inside the same transaction as the mission row and arc state through the
//! shared `crate::standings::mutation` writer, so standing value, history row,
//! mission removal and arc updates commit or roll back together; `despawn` and
//! `OnAgentMissionChange` only run after that commit.
//! Offers freeze their integer gross ISK and LP on the mission row through
//! `reward_quote`: the character's effective `negotiationPercentage` (Negotiation)
//! decides the ISK factor, and the issuing agent's NPC division picks the
//! Connections skill whose effective level adds a tenth of the base LP each.
//! Saved amounts are never repriced. Completion reads the pilot's current
//! Social/booster standing-gain multiplier from one Fit before the market lock,
//! then only scales the positive configured gain rates inside the settlement
//! transaction.
//! Authored ISK bonus quantities and minute windows are frozen on new offers;
//! acceptance starts the clock. Completion posts primary and unexpired bonus
//! rewards independently with corporation taxes in the same wallet-journal transaction.
use infinity_core::time::{filetime_now};
use super::*;
use crate::standings;
use super::inventory::{MissionInventory, Preparation, plan_goods, take_goods};
use infinity_storage::{Executor, transaction::TransactionContext};
use infinity_service::{identity::Identity, outbox::{Notifications, OperationSink}};
use infinity_economy::{wallets::WalletEvents, bounty::reward_tax::LoyaltyRewards};
use infinity_service::call::{db_err, CallError, CallResult};
use infinity_service::values::keyval;
use infinity_core::{consts::{FLAG_CARGO, FLAG_HANGAR, TYPE_CREDITS}, messages};
use infinity_sde::Sde;
use marshal::Value;
use std::{collections::HashSet, future::Future, sync::Arc};
/// Client appConst.refAgentMissionReward and refCorporationTaxAgentRewards.
const REF_MISSION_REWARD: i32 = 33;
const REF_MISSION_TAX: i32 = 93;
/// Client appConst.refAgentMissionTimeBonusReward and refCorporationTaxAgentBonusRewards.
const REF_MISSION_BONUS: i32 = 34;
const REF_MISSION_BONUS_TAX: i32 = 94;
pub trait MissionEvents: Notifications {
    fn mission_requested(&mut self, char_id: i64, agent_id: i64, mission_id: i64, occurred_at: i64);
    fn mission_accepted(&mut self, char_id: i64, agent_id: i64, mission_id: i32);
    fn mission_completed(&mut self, char_id: i64, agent_id: i64, mission_id: i32, details: infinity_service::facts::MissionCompletionDetails);
    fn epic_arc_completed(&mut self, char_id: i64, arc_id: i64, faction_id: Option<i64>, occurred_at: i64);
}

/// Basic-agent admission uses the canonical skill-adjusted standing triple.
pub async fn access_refusal(db: &(impl Executor + ?Sized), fit: &infinity_dogma::Evaluator, character: i64, agent: &Agent) -> Result<Option<String>, CallError> {
    let needed = standings::required_for_level(agent.level);
    let have = standings::bonuses::effective(db, fit, character, agent.id, agent.corp_id, agent.faction_id).await?;
    Ok((have < needed).then(|| messages::mission_standing_requirement_message(needed, have)))
}

/// Only a valid accepted kill hand-in needs the actor's encounter fact.
pub fn encounter_required(m: &Mission, agent: &Agent) -> bool {
    m.state == STATE_ACCEPTED && m.hand_in_agent() == agent.id && m.kind == Kind::Kill
}

/// Stored mission authority and cargo readiness; kill completion is an actor fact.
pub async fn ready(db: &(impl Executor + ?Sized), sde: &Sde, identity: Identity, m: &Mission, agent: &Agent, kill_done: bool) -> Result<bool, CallError> {
    if m.state != STATE_ACCEPTED || m.hand_in_agent() != agent.id { return Ok(false); }
    Ok(match m.kind {
        Kind::Kill => kill_done,
        Kind::Talk => true,
        Kind::Courier | Kind::Trade => match m.cargo {
            Some(cargo) => has_goods(db, sde, identity, agent.station_id, cargo).await?,
            None => true,
        },
        Kind::Interaction => false,
    })
}

/// Remove the offered journal row before the caller despawns its transient site.
pub async fn remove_offer(db: &(impl Executor + ?Sized), character: i64, agent: i64) -> Result<(), CallError> {
    infinity_storage::dao::missions::remove(db, character, agent).await.map_err(db_err)?;
    Ok(())
}
use infinity_dogma::Key;
use infinity_core::consts::dogma::ATTR_SKILL_LEVEL;

/// SDE dgmAttributeTypes.negotiationPercentage: the character's effective agent-pay
/// factor; Negotiation (invTypes 3356) raises it through effects 403/404.
const ATTR_MISSION_PAY_FACTOR: i32 = 355;
/// NPC division (client npccorporationdivisions) selects the Connections skill (SDE
/// invTypes) whose effective level adds one tenth of the base LP per level.
const DIVISION_LP_SKILL: [(i64, i32); 3] = [(22, 3894), (23, 3893), (24, 3895)];
/// The whole-LP divisor: base LP times (DIVISOR + level) over DIVISOR.
const LP_LEVEL_DIVISOR: i128 = 10;

/// One integer gross quote frozen into an offer: ISK by the effective negotiation
/// pay factor (floored once, exact integers when the factor is one), LP by the
/// division Connections skill's effective level (a tenth of base each). Unknown
/// divisions keep the base LP. Negative or non-finite inputs are refused, never
/// truncated into a written reward.
pub fn reward_quote(fit: &infinity_dogma::Evaluator, division: i64, (isk, lp): (i64, i64)) -> Result<(i64, i64), CallError> {
    let isk = quote_isk(fit.value(Key::Char, ATTR_MISSION_PAY_FACTOR), isk)?;
    let lp = match DIVISION_LP_SKILL.iter().find(|(d, _)| *d == division) {
        Some(&(_, skill)) => quote_lp(effective_level(fit, skill)?, lp)?,
        None => quote_lp(0, lp)?,
    };
    Ok((isk, lp))
}

/// An effective Connections level; non-integral or negative values are data
/// faults, not quotes.
fn effective_level(fit: &infinity_dogma::Evaluator, skill: i32) -> Result<i64, CallError> {
    let level = fit.value(Key::Skill(skill), ATTR_SKILL_LEVEL);
    if !level.is_finite() || level < 0.0 || level.fract() != 0.0 {
        return Err(CallError::Internal(anyhow::anyhow!("invalid effective skill level {level}")));
    }
    Ok(level as i64)
}

/// `base` scaled by the negotiated factor, floored once; identity keeps the
/// exact integer and an infinite or out-of-range result is refused.
fn quote_isk(factor: f64, base: i64) -> Result<i64, CallError> {
    if base < 0 || !factor.is_finite() || factor <= 0.0 {
        return Err(CallError::Internal(anyhow::anyhow!("invalid mission ISK quote")));
    }
    if factor == 1.0 { return Ok(base); }
    let scaled = (base as f64 * factor).floor();
    if !(i64::MIN as f64..-(i64::MIN as f64)).contains(&scaled) {
        return Err(CallError::Internal(anyhow::anyhow!("mission ISK reward out of range")));
    }
    Ok(scaled as i64)
}

/// `base` plus `level` tenths of itself in integer arithmetic.
fn quote_lp(level: i64, base: i64) -> Result<i64, CallError> {
    if base < 0 || level < 0 {
        return Err(CallError::Internal(anyhow::anyhow!("invalid mission LP quote")));
    }
    let scaled = i128::from(base)
        .checked_mul(LP_LEVEL_DIVISOR + i128::from(level))
        .ok_or_else(|| CallError::Internal(anyhow::anyhow!("mission LP reward out of range")))?
        / LP_LEVEL_DIVISOR;
    i64::try_from(scaled).map_err(|_| CallError::Internal(anyhow::anyhow!("mission LP reward out of range")))
}
/// (ISK, LP) rewards by agent level.
pub fn rewards(level: i64) -> (i64, i64) {
    let index = if (1..=4).contains(&level) { (level - 1) as usize } else { 4 };
    let reward = &infinity_config::game().missions.rewards[index];
    (reward.isk, reward.lp)
}

fn mission_from(r: infinity_storage::dao::missions::MissionRow, data: &infinity_sde::missions::Mission) -> Mission {
    Mission {
        agent_id: r.agent_id,
        mission_id: r.mission_id,
        name_id: data.name_id.unwrap_or(0),
        briefing_id: data.message("messages.mission.briefing").unwrap_or(0),
        dungeon_id: r.dungeon_id,
        faction_id: r.faction_id,
        state: r.state,
        system_id: r.system_id,
        pos: [r.x, r.y, r.z],
        reward_isk: r.reward_isk,
        reward_lp: r.reward_lp,
        bonus_isk: r.bonus_isk,
        bonus_minutes: r.bonus_minutes,
        accepted_at: r.accepted_at,
        kind: Kind::of_code(&r.kind),
        arc_id: r.arc_id,
        dest_agent: r.dest_agent,
        cargo: r.cargo_type.zip(r.cargo_qty),
    }
}

pub async fn missions_of(db: &(impl Executor + ?Sized), sde: &Sde, me: i64, agent_id: Option<i64>) -> Result<Vec<Mission>, CallError> {
    Ok(infinity_storage::dao::missions::missions_of(db, me, agent_id).await.map_err(db_err)?.into_iter()
        .filter_map(|r| sde.missions.get(r.mission_id).map(|data| mission_from(r, data))).collect())
}

pub async fn mission_with(db: &(impl Executor + ?Sized), sde: &Sde, me: i64, agent_id: i64) -> Result<Option<Mission>, CallError> {
    Ok(missions_of(db, sde, me, Some(agent_id)).await?.into_iter().next())
}

/// A mission message ID of this mission (`messages.mission.accepted.agentsays`...).
pub async fn message(sde: &Sde, mission_id: i32, key: &str) -> Result<Option<i64>, CallError> {
    let mission = sde.missions.get(mission_id).ok_or_else(|| CallError::Internal(anyhow::anyhow!("missing mission {mission_id}")))?;
    Ok(mission.message(key))
}


fn eligible_kill(m: &infinity_sde::missions::Mission, dungeon: &infinity_sde::dungeons::Dungeon, level: i32) -> bool {
    m.template.as_deref() == Some("agent.missionTemplatizedContent_BasicKillMission")
        && dungeon.difficulty == Some(i64::from(level)) && m.has_name
        && m.has_message("messages.mission.briefing")
}

/// Offer one of the build's kill missions at the agent's level, sited in the agent's system.
/// The caller projects its already-loaded character fit; the quote is frozen
/// on the row and never recomputed on view, acceptance or completion.
pub async fn offer(db: &(impl Executor + ?Sized), outbox: &mut impl MissionEvents, sde: &Sde, me: i64, user: i64, agent: &Agent, quote: impl FnOnce() -> Result<(i64, i64), CallError> + Send, at: i64, position: impl FnOnce() -> infinity_core::vector::V3 + Send, roll: impl FnOnce() -> f64 + Send) -> Result<(), CallError> {
    let level = agent.level.clamp(1, 5) as i32;
    let candidates: Vec<_> = sde.missions.iter().filter_map(|m| {
        let dungeon = sde.dungeons.get(i64::from(m.dungeon_id?))?;
        eligible_kill(m, dungeon, level).then_some((m, dungeon))
    }).collect();
    let (pick, dungeon) = candidates.get((roll() * candidates.len() as f64) as usize)
        .copied().ok_or_else(|| CallError::Internal(anyhow::anyhow!("no level {level} kill missions")))?;
    let dungeon_id = pick.dungeon_id.unwrap_or(0);
    let faction_id = dungeon.faction_id.unwrap_or(0);
    let pos = position();
    let (isk, lp) = quote()?;
    let inserted = infinity_storage::dao::missions::offer(db, &infinity_storage::dao::missions::Offer {
        character_id: me, agent_id: agent.id, mission_id: pick.mission_id, dungeon_id,
        faction_id, state: STATE_OFFERED, system_id: agent.system_id, pos,
        reward_isk: isk, reward_lp: lp, offered_at: at,
    }).await.map_err(db_err)?;
    if inserted > 0 {
        infinity_storage::dao::missions::freeze_bonus(db, me, agent.id, pick.bonus_isk, pick.bonus_minutes).await.map_err(db_err)?;
        outbox.mission_requested(me, agent.id, i64::from(pick.mission_id), at);
    }
    tracing::info!(user, "agent {}: offered mission {} (dungeon {})", agent.id, pick.mission_id, dungeon_id);
    Ok(())
}

// ---------------------------------------------------------------- epic arcs


pub async fn is_arc_agent(sde: &Sde, agent_id: i64) -> Result<bool, CallError> {
    Ok(sde.missions.steps().any(|s| s.agent == agent_id))
}

/// The arc step this agent has for us next: the start of an arc we haven't begun, or a
/// step our progress has unlocked.
pub async fn next_arc_step(db: &(impl Executor + ?Sized), sde: &Sde, me: i64, agent_id: i64) -> Result<Option<i32>, CallError> {
    let rows = infinity_storage::dao::missions::arc_progress(db, me).await.map_err(db_err)?;
    let begun: HashSet<i64> = rows.iter().map(|r| r.arc_id).collect();
    let unlocked: HashSet<i32> = rows.iter().filter(|r| r.state == "unlocked").map(|r| r.mission_id).collect();
    Ok(sde.missions.steps().find(|s| s.agent == agent_id && (unlocked.contains(&s.mission_id) || (s.start && !begun.contains(&s.arc)))).map(|s| s.mission_id))
}


/// Freeze the canonical arc reward quote before opening the offer transaction.
pub fn arc_reward_quote(sde: &Sde, fit: &infinity_dogma::Evaluator, division_id: i64, mission_id: i32) -> Result<Option<(i64, i64)>, CallError> {
    if sde.missions.step(mission_id).is_none() { return Ok(None); }
    let mission = sde.missions.get(mission_id).ok_or_else(|| CallError::Internal(anyhow::anyhow!("missing mission {mission_id}")))?;
    let base_isk = if mission.reward_type == Some(TYPE_CREDITS as i32) { mission.reward_quantity.expect("credit reward quantity is NULL") } else { 0 };
    reward_quote(fit, division_id, (base_isk, mission.reward_lp.unwrap_or(0))).map(Some)
}

/// Offer an epic arc step: its content (kill site, courier cargo, trade goods...) and
/// rewards come from the mission's own data, quoted and frozen like a basic offer.
pub async fn offer_arc(db: &(impl Executor + ?Sized), outbox: &mut impl MissionEvents, sde: &Sde, me: i64, user: i64, agent: &Agent, mission_id: i32, quote: (i64, i64), at: i64, position: impl FnOnce() -> infinity_core::vector::V3 + Send) -> Result<(), CallError> {
    let Some(step) = sde.missions.step(mission_id) else { return Ok(()) };
    let r = sde.missions.get(mission_id).ok_or_else(|| CallError::Internal(anyhow::anyhow!("missing mission {mission_id}")))?;
    let dungeon_id = r.dungeon_id.unwrap_or(0);
    let faction_id = r.dungeon_id.and_then(|id| sde.dungeons.get(i64::from(id))).and_then(|d| d.faction_id).or(r.faction_id).unwrap_or(0);
    let (reward_isk, reward_lp) = quote;
    let kind = Kind::of_template(r.template.as_deref().unwrap_or_default());
    // Talk-to-agent and courier steps end at the agent of the step that follows.
    let dest = match kind {
        Kind::Talk | Kind::Courier => step.next.first().and_then(|n| sde.missions.step(*n)).map(|s| s.agent).filter(|a| *a != agent.id),
        _ => None,
    };
    let cargo_type = r.cargo_type;
    let cargo_qty: Option<i32> = cargo_type.map(|_| r.cargo_qty.unwrap_or(1).max(1));
    let pos = position();
    let inserted = infinity_storage::dao::missions::offer_arc(db, &infinity_storage::dao::missions::ArcOffer {
        offer: infinity_storage::dao::missions::Offer {
            character_id: me, agent_id: agent.id, mission_id, dungeon_id,
            faction_id, state: STATE_OFFERED, system_id: agent.system_id, pos,
            reward_isk, reward_lp, offered_at: at,
        },
        kind: kind.code(), arc_id: step.arc, dest_agent: dest, cargo_type, cargo_qty,
    }).await.map_err(db_err)?;
    if inserted > 0 {
        infinity_storage::dao::missions::freeze_bonus(db, me, agent.id, r.bonus_isk, r.bonus_minutes).await.map_err(db_err)?;
        outbox.mission_requested(me, agent.id, i64::from(mission_id), at);
    }
    tracing::info!(user, "agent {}: offered epic arc {} step {mission_id} ({kind:?})", agent.id, step.arc);
    Ok(())
}

/// agentMgr.GetMyEpicArcStatus() -> {arcID: {missionID: (acceptedDate, completedDate,
/// quitDate, nameID)}} (epicArcController._GetMissionStatus).
pub async fn epic_arc_status(db: &(impl Executor + ?Sized), sde: &Sde, me: i64) -> CallResult {
    let rows = infinity_storage::dao::missions::arc_status(db, me).await.map_err(db_err)?;
    let mut by_arc: Vec<(i64, Vec<(Value, Value)>)> = vec![];
    for r in rows {
        let Some(data) = sde.missions.get(r.mission_id) else { continue };
        let arc = r.arc_id;
        let stamp = |v: Option<i64>| v.map(Value::Int).unwrap_or(Value::None);
        let status = keyval([("acceptedDate", stamp(r.accepted_at)), ("completedDate", stamp(r.completed_at)), ("quitDate", stamp(r.quit_at)), ("nameID", stamp(data.name_id))]);
        match by_arc.last_mut() {
            Some((a, list)) if *a == arc => list.push((Value::Int(r.mission_id as i64), status)),
            _ => by_arc.push((arc, vec![(Value::Int(r.mission_id as i64), status)])),
        }
    }
    Ok(Value::Dict(by_arc.into_iter().map(|(arc, list)| (Value::Int(arc), Value::Dict(list))).collect()))
}

// ---------------------------------------------------------------- cargo

/// Where a pilot can hand goods in at `station`: its hangar there, or its ship's cargo
/// while docked there.
async fn goods_at(db: &(impl Executor + ?Sized), sde: &Sde, identity: Identity, station: i64, type_id: i32) -> Result<Vec<infinity_storage::dao::items::loading::Item>, CallError> {
    let me = identity.char_id;
    let ship = if identity.station_id == Some(station) { identity.ship_id.unwrap_or(0) } else { 0 };
    infinity_service::items::load_items(db, sde, infinity_storage::dao::items::loading::ItemQuery::OwnerTypeTwoLocations(me, type_id, station, FLAG_HANGAR, ship, FLAG_CARGO)).await.map_err(db_err)
}

pub async fn has_goods(db: &(impl Executor + ?Sized), sde: &Sde, identity: Identity, station: i64, (type_id, qty): (i32, i32)) -> Result<bool, CallError> {
    let available = goods_at(db, sde, identity, station, type_id).await?.iter().try_fold(0_i128, |total, item| {
        total.checked_add(i128::from(infinity_service::item_volume::stack_size(item.singleton, item.quantity)))
    }).ok_or_else(|| CallError::Internal(anyhow::anyhow!("mission inventory quantity overflow")))?;
    Ok(available >= i128::from(qty))
}



/// Close a mission: take delivered goods, pay its rewards (ISK, LP-less items into the
/// hangar at `agent`'s station) and, for an arc step, unlock what follows (`choice`: the
/// branch an agent interaction picked).
pub async fn finish<O, G, GFut, D, DFut>(db: &impl TransactionContext<O>, sde: &Arc<Sde>, identity: Identity, m: &Mission, agent: &Agent, issuer: &Agent, choice: Option<usize>, gain: G, dispatch: D) -> Result<(), CallError>
where O: Default + MissionEvents + MissionInventory + WalletEvents + LoyaltyRewards<Mutation = standings::LoyaltyMutation> + OperationSink<()>,
    G: FnOnce(i64) -> GFut + Send, GFut: Future<Output = Result<f64, CallError>> + Send,
    D: FnOnce((), O) -> DFut + Send, DFut: Future<Output = Result<(), CallError>> + Send {
    let me = identity.char_id;
    let ship = if identity.station_id == Some(agent.station_id) { identity.ship_id.unwrap_or(0) } else { 0 };
    let fact_ship = identity.ship_id.filter(|id| *id > 0);
    let fact_system = identity.system_id.filter(|id| *id > 0);
    let fact_station = identity.station_id.filter(|id| *id > 0);
    let cargo = if matches!(m.kind, Kind::Courier | Kind::Trade) { m.cargo } else { None };
    let mut reward = None;
    let mut unlocked = Vec::new();
    if m.arc_id.is_some() {
        if let Some(data) = sde.missions.get(m.mission_id) {
            if let (Some(type_id), Some(quantity)) = (data.reward_type.filter(|id| *id != TYPE_CREDITS as i32), data.reward_quantity) {
                reward = Some((type_id, quantity.max(1)));
            }
        }
        let next = sde.missions.step(m.mission_id).map(|s| s.next.clone()).unwrap_or_default();
        unlocked = match choice {
            Some(k) => next.get(k).or(next.last()).copied().into_iter().collect(),
            None => next,
        };
    }
    let mission_id = m.mission_id;
    let mission_agent = m.agent_id;
    let arc = m.arc_id;
    let completed_arc = sde.missions.step(m.mission_id)
        .filter(|step| Some(step.arc) == arc && step.next.is_empty())
        .map(|step| (step.arc, step.faction_id));
    let offered_interaction = m.state == STATE_OFFERED && m.kind == Kind::Interaction;
    let reward_isk = m.reward_isk;
    let reward_lp = m.reward_lp;
    let name_id = (m.name_id != 0).then_some(m.name_id);
    let (agent_id, corp, faction, level, station) = (agent.id, agent.corp_id, agent.faction_id, agent.level, agent.station_id);
    let stamp = filetime_now();
    let (bonus_isk, bonus_accepted_at, bonus_minutes) = (m.bonus_isk, m.accepted_at, m.bonus_minutes);
    let completion_details = infinity_service::facts::MissionCompletionDetails {
        agent_division: issuer.division_id,
        agent_level: i32::try_from(issuer.level).map_err(|error| CallError::Internal(error.into()))?,
        agent_faction: issuer.faction_id,
        occurred_at: stamp,
    };
    // The positive standing gain is quoted once from the pilot's current skills and
    // boosters, before the market lock; only the scalar crosses into the transaction.
    let gain_multiplier = gain(stamp).await?;
    let arc_states = arc.map(|_| {
        let mut states = vec![(mission_id, "completed", Some(stamp))];
        states.extend(unlocked.into_iter().map(|id| (id, "unlocked", None)));
        states.sort_by_key(|row| row.0);
        std::sync::Arc::new(states)
    });
    let _lock = infinity_economy::market::lock().await;
    db.transaction(
        move |tx, outbox: &mut O| {
            let arc_states = arc_states.clone();
            let sde = sde.clone();
            Box::pin(async move {
                standings::mutation::mission_completed(tx, outbox, me, agent_id, corp, faction, level, gain_multiplier, name_id, stamp).await?;
                use infinity_storage::dao::items::parent_locks::{LockRequest, LockStrength};
                let goods = if let Some(cargo) = cargo {
                    Some(plan_goods(tx, &sde, me, station, ship, cargo).await?)
                } else { None };
                let mut reward_plan = if arc.is_some() {
                    if let Some((type_id, qty)) = reward {
                        Some((O::capture(tx, &sde, me, station, type_id).await?, qty))
                    } else { None }
                } else { None };
                let source_hull = goods.as_ref().is_some_and(|(items, changes)| items.iter().any(|item| item.location_id == ship && changes.contains_key(&item.item_id)));
                let locks = if source_hull || reward_plan.as_ref().is_some_and(|(prep, _)| !prep.is_excluded()) {
                    let mut requests: Vec<_> = goods.as_ref().into_iter().flat_map(|(_, changes)| changes.keys())
                        .map(|&item_id| LockRequest { item_id, strength: LockStrength::Update }).collect();
                    if source_hull {
                        requests.push(LockRequest { item_id: ship, strength: LockStrength::Update });
                    }
                    let mut candidates = Vec::new();
                    if let Some((preparation, _)) = &reward_plan {
                        if let Some(request) = preparation.candidate_request() {
                            if !requests.iter().any(|mandatory| mandatory.item_id == request.item_id) {
                                candidates.push(request.item_id);
                            }
                            requests.push(request);
                        }
                    }
                    Some(infinity_service::items::custody::lock_items(tx, &sde, &requests, &candidates).await?)
                } else {
                    None
                };
                if let Some((items, changes)) = goods {
                    take_goods(tx, &sde, outbox, items, changes).await?;
                }
                if offered_interaction && infinity_storage::dao::missions::accept_offered(tx, me, mission_agent, mission_id, STATE_OFFERED, STATE_ACCEPTED, stamp).await.map_err(db_err)? == 0 {
                    return Err(infinity_service::call::notify_error(messages::MISSION_DELIVER_TO_STATION_HANGAR));
                }
                if offered_interaction {
                    outbox.mission_accepted(me, mission_agent, mission_id);
                }
                if infinity_storage::dao::missions::remove_observed(tx, me, mission_agent, mission_id, STATE_ACCEPTED).await.map_err(db_err)? == 0 {
                    return Err(infinity_service::call::notify_error(messages::MISSION_DELIVER_TO_STATION_HANGAR));
                }
                outbox.operation(());
                let gross = infinity_core::isk::IskAmount::from_whole_isk(i128::from(reward_isk))
                    .ok_or(infinity_core::isk::AmountError)?;
                infinity_economy::bounty::reward_tax::settle_reward(tx, outbox, me, gross, Some(infinity_economy::bounty::reward_tax::LoyaltyReward {
                    issuer: corp, amount: reward_lp,
                    mutation: standings::LoyaltyMutation {
                        reason: infinity_service::facts::LoyaltyReason::MissionReward,
                        occurred_at: filetime_now(),
                        context: infinity_service::facts::FactContext { corporation_id: None, alliance_id: None, faction_id: None, ship_id: fact_ship, ship_type_id: None, system_id: fact_system, station_id: fact_station, origin: infinity_service::facts::FactOrigin::Natural },
                    },
                }), &infinity_storage::dao::wallets::journal::Entry {
                    actor_id: me, entry_type_id: REF_MISSION_REWARD,
                    owner_id1: agent_id, owner_id2: me, reference_id: i64::from(mission_id),
                    created_at: stamp, description: "Agent mission reward",
                    market_transaction_id: None, order_id: None, side: 1,
                }, REF_MISSION_TAX).await?;
                // Admission is checked after the existing locks and primary settlement,
                // not against the pre-lock standing-gain quote's timestamp.
                if bonus_isk > 0 && super::bonus_remaining(bonus_accepted_at, bonus_minutes, filetime_now()) > 0 {
                    let bonus = infinity_core::isk::IskAmount::from_whole_isk(i128::from(bonus_isk)).ok_or(infinity_core::isk::AmountError)?;
                    infinity_economy::bounty::reward_tax::settle_reward(tx, outbox, me, bonus, None, &infinity_storage::dao::wallets::journal::Entry {
                        actor_id: me, entry_type_id: REF_MISSION_BONUS,
                        owner_id1: agent_id, owner_id2: me, reference_id: i64::from(mission_id),
                        created_at: stamp, description: "Agent mission time bonus",
                        market_transaction_id: None, order_id: None, side: 1,
                    }, REF_MISSION_BONUS_TAX).await?;
                }
                if let Some(arc) = arc {
                    if let Some((preparation, qty)) = &mut reward_plan {
                        outbox.deposit_prepared(tx, &sde, preparation, *qty, locks.as_ref()).await?;
                    }
                    for &(id, state, state_stamp) in arc_states.as_ref().unwrap().iter() {
                        if offered_interaction && id == mission_id && state == "completed" {
                            infinity_storage::dao::missions::set_arc_state(tx, me, arc, id, "accepted", Some(stamp)).await.map_err(db_err)?;
                        }
                        infinity_storage::dao::missions::set_arc_state(tx, me, arc, id, state, state_stamp).await.map_err(db_err)?;
                    }
                }
                outbox.mission_completed(me, mission_agent, mission_id, completion_details);
                if let Some((arc_id, faction_id)) = completed_arc {
                    outbox.epic_arc_completed(me, arc_id, faction_id, stamp);
                }
                outbox.notify_client("OnAgentMissionChange", vec![Value::str("completed"), Value::Int(mission_agent)]);
                Ok(())
            })
        },
        dispatch,
    ).await?;
    Ok(())
}

/// An agent interaction's answers: messages.mission.option<N>.charsays.
pub async fn options(sde: &Sde, mission_id: i32) -> Result<Vec<i64>, CallError> {
    let mut out = vec![];
    for n in 1..=4 {
        match message(sde, mission_id, &format!("messages.mission.option{n}.charsays")).await? {
            Some(id) => out.push(id),
            None => break,
        }
    }
    Ok(out)
}



/// End a mission without paying it: decline an offer or quit an accepted one.
/// The standing loss, the guarded removal of the observed mission row, a quit
/// step's arc updates, the despawn operation and `OnAgentMissionChange` are one
/// transaction; a zero-row removal refuses the whole batch so standing is never
/// charged for a mission that is already gone. Despawn and notifications run
/// only after commit. `quit == true` journals a failed mission, not a declined
/// one; a quit arc step's retry (usually itself) is unlocked again.
pub async fn end_mission<O, D, DFut>(db: &impl TransactionContext<O>, sde: &Sde, me: i64, mission: &Mission, agent: &Agent, quit: bool, dispatch: D) -> Result<(), CallError>
where O: Default + Notifications + OperationSink<()>, D: FnOnce((), O) -> DFut + Send, DFut: Future<Output = Result<(), CallError>> + Send {
    let (agent_id, corp) = (agent.id, agent.corp_id);
    let (mission_id, state) = (mission.mission_id, mission.state);
    let name_id = (mission.name_id != 0).then_some(mission.name_id);
    let stamp = filetime_now();
    // A quit arc step can be taken up again (its fail mission, usually itself);
    // declining an offer never touches arc progress.
    let arc = if quit { mission.arc_id.map(|arc| (arc, sde.missions.step(mission_id).and_then(|s| s.fail).unwrap_or(mission_id))) } else { None };
    db.transaction(
        move |tx, outbox: &mut O| {
            Box::pin(async move {
                standings::mutation::mission_declined(tx, outbox, me, agent_id, corp, name_id, quit, stamp).await?;
                if infinity_storage::dao::missions::remove_observed(tx, me, agent_id, mission_id, state).await.map_err(db_err)? == 0 {
                    return Err(infinity_service::call::notify_error(messages::MISSION_DELIVER_TO_STATION_HANGAR));
                }
                if let Some((arc, retry)) = arc {
                    // Ascending mission_id order; equal ids keep quit-then-unlocked.
                    let mut writes = [(mission_id, "quit", Some(stamp)), (retry, "unlocked", None)];
                    writes.sort_by_key(|write| write.0);
                    for (id, state, state_stamp) in writes {
                        infinity_storage::dao::missions::set_arc_state(tx, me, arc, id, state, state_stamp).await.map_err(db_err)?;
                    }
                }
                outbox.operation(());
                outbox.notify_client("OnAgentMissionChange", vec![Value::str(if quit { "quit" } else { "offer_declined" }), Value::Int(agent_id)]);
                Ok(())
            })
        },
        dispatch,
    ).await
}


#[cfg(test)] mod tests;
