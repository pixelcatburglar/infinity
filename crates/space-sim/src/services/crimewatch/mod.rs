//! Crimewatch: combat timers, criminal and disapproval flags, engagements,
//! safety level, security status, CONCORD and killmails
//! (eve/client/script/ui/services/crimewatchSvc.py, crimewatch.const).
//!
//! Activating a weapon on another pilot's ship is legal against opponents in an active war,
//! criminals or suspects, configured outlaws, pilots you are engaged with, and anywhere outside empire space.
//! Otherwise it is a criminal act: the aggressor loses security status and is flagged criminal; in high-sec
//! CONCORD destroys their ship after a response time that grows as security falls, unless
//! CONCORD responses are disabled. Aggression starts weapons and PvP timers and a mutual
//! engagement regardless; their durations are operator policies.
//! Entosis Link activation and successful Phenomena Generator pulses also
//! start the weapons timer without player aggression.
//!
//! A lost player ship writes a killmail (game.killmails) naming attackers within the configured
//! window; an illegal kill costs those aggressors more security status. Killing NPCs that carry
//! a bounty slowly raises it. Security adjustments and CONCORD response delays are configurable.
//! CONCORD responses use the crime system's actor timer; character expiry timers
//! follow pilots across systems and stations on Tokio tasks. These timers and flags
//! are in memory; at startup active persisted kill rights restore their suspect flags
//! without extending their deadlines. Other timers and flags are lost on restart.
//! Six character deadlines (weapons, PvP, NPC, criminal, suspect and
//! disapproval) follow pilots across systems and stations on one Tokio expiry
//! worker per live (character, kind); start, restart, shorten and clear switch
//! its generation so a late worker can never publish the old state, while a
//! natural refresh keeps the running worker and its later deadline. Criminal
//! and suspect share the client's fourth timer slot with criminal winning;
//! disapproval has its own timer plus a system flag roster that `GetClientStates`
//! also catches up because the client's session change forgets only criminal
//! flags. Accepted damage involving an explicit NPC on either side refreshes
//! the NPC timer; forced losses and refused or zero damage never do. The
//! safety level is persisted per character in game.characters and written
//! only through the shared setter (the bound `SetSafetyLevel` call and
//! `/cwatch safety`). A confirmed preference is enforced when a new hostile
//! action or an accepted assistance is admitted: the server reads only the
//! published value and never queries it again on a repeat. Accepted remote
//! assistance inherits the recipient's remaining deadlines; the client is
//! not pushed a new value and refreshes its own display at the next login,
//! ship swap or system change. Dynamic war and security invalidation of an
//! activation that is already running remains a limitation. CONCORD responses are generation tickets in `State.concord`:
//! clearing a criminal flag cancels the queued response, a later crime
//! reserves a fresh generation, and both the timer admission and the final
//! damage guard recheck the ticket plus the live ship, membership and ignore
//! state.
//! A pilot's persistent GM NPC-ignore flag only fences the CONCORD admission:
//! a response scheduled before the flag is set arrives as a no-op while the pilot
//! stays ignored; clearing it does not request CONCORD for crimes committed while
//! it was set, and ordinary crime policy is unchanged.
//! Killmail records, kill-report notifications and security penalties commit together;
//! damage contributions remain in memory until that transaction commits.
//! Player ship and capsule map losses commit in the same transaction as the killmail.
//! System security comes from the startup SDE map; character security is persisted in game data.
//! A wreck or loot container's frozen rights tuple decides who takes freely;
//! an unauthorized take in empire space publishes a frozen suspect deadline
//! inside the committing finish, and a take whose commit stays unproven keeps
//! the character's single pending obligation until one explicit proof
//! (`GetClientStates`, a safety write or the next risky take) settles it.
//! Duel invitations are session/location-bound, expire on the client's offer
//! deadline, and accept into this same engagement authority after the accepted
//! fact commits. Refusal, expiry and reconnect never create a fact. Engagement
//! workers follow extensions, remove both legal-attack entries on expiry and
//! notify both parties; reconnect restores only still-live memory engagements.
//! Faction police use a separate, transient actor pursuit: low security or
//! effective empire standing summons real group-182 NPCs after a warning.
//! Admission and committed scalar notices evaluate once; departure, cloak,
//! warp and lost locks recycle the officers without criminal flags or DB polling.
pub(crate) mod control;
mod corp_registry;
mod crimewatch;
mod duels;
pub(crate) mod killmails;
pub(crate) mod asset_report;
pub(crate) mod timers;
pub(crate) mod safety;
pub(crate) mod assistance;
pub(crate) mod consequences;
pub(crate) mod law;
pub(crate) mod aggression;
pub(crate) mod loot;
pub(crate) mod loot_completion;
mod war_statistic_mgr;
pub(crate) mod safe_logoff;
pub(crate) mod police;

use infinity_service::call::{db_err, Call, CallError, CallResult};
use killmails::killmails;
use crate::client::{Client};
use infinity_core::time::filetime_now;
use infinity_core::consts::FILETIME_SECOND;
use crate::db::Db;
use infinity_storage::Executor;
use crate::db::outbox::Outbox;
use infinity_core::messages;
use crate::space::{World};
use infinity_core::time::seconds_to_ms;
use marshal::Value;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, Weak};
use tracing::warn;

// crimewatch.const
const WEAPONS_IDLE: i64 = 100;
const WEAPONS_TIMER: i64 = 102;
const PVP_IDLE: i64 = 200;
const PVP_TIMER: i64 = 202;
const CRIMINAL_IDLE: i64 = 300;
const CRIMINAL_TIMER: i64 = 303;
const SUSPECT_TIMER: i64 = 304;
const NPC_IDLE: i64 = 400;
const NPC_TIMER: i64 = 402;
const DISAPPROVAL_IDLE: i64 = 500;
const DISAPPROVAL_TIMER: i64 = 502;

/// Existing CONCORD response formula's minimum security input, distinct from the high-sec threshold.
const CONCORD_MIN_SECURITY: f64 = 0.5;
// notificationconst
const NOTIFICATION_KILL_REPORT_VICTIM: i32 = 140;
const NOTIFICATION_KILL_REPORT_FINAL_BLOW: i32 = 141;
const NOTIFICATION_GROUP_WAR: i32 = 8;

#[derive(Default)]
struct Pilot {
    weapons_until: i64,
    pvp_until: i64,
    criminal_until: i64,
    suspect_until: i64,
    npc_until: i64,
    disapproval_until: i64,
    /// Whether the character ever held an active disapproval flag this
    /// process; drives the `GetClientStates` idle catch-up.
    had_disapproval: bool,
    /// Current expiry-worker generation per `control::TimerKind` slot.
    timer_generations: [u64; 6],
    /// Confirmed safety preference. `None` is unpublished; `unavailable`
    /// refuses every new safety decision until a proof or an explicit set.
    safety: Option<control::SafetyLevel>,
    safety_unavailable: bool,
    /// Owner token of the one live queued safety write.
    safety_pending: Option<u64>,
    /// One pending loot-theft consequence this character's persistent take
    /// may owe; the slot serializes the attempt's commit proof and survives
    /// logout but not restart.
    pending_loot: Option<std::sync::Arc<loot_completion::PendingLootConsequence>>,
    safety_next: u64,
    /// Highest publication token applied; an older writer can never replace it.
    safety_published: u64,
    /// One publication gate per character. Safety writes and security writes
    /// both take it; the payload routes a writer to the shared scalar without
    /// keeping a second owner map.
    publication_gate: std::sync::OnceLock<std::sync::Arc<tokio::sync::Mutex<Publication>>>,
}

/// Ordering data held by one character's publication gate.
pub(crate) struct Publication {
    /// Resident scalar, if any hull of this character still holds it.
    pub(crate) security: std::sync::Weak<crate::space::combat::law::SecurityFact>,
    /// Next even version a security writer may reserve. Odd values are never stored.
    next_even: u64,
}

impl Default for Publication {
    fn default() -> Self { Self { security: std::sync::Weak::new(), next_even: 2 } }
}

impl Publication {
    /// Reserve the odd version that precedes the next even publication.
    /// Overflow seals the scalar instead of wrapping the counter.
    pub(crate) fn reserve(&mut self) -> Option<u64> {
        let even = self.next_even;
        let next = even.checked_add(2)?;
        self.next_even = next;
        Some(even - 1)
    }

    /// Remember the scalar a cold attach created. A live scalar is kept.
    pub(crate) fn install(&mut self, fact: &std::sync::Arc<crate::space::combat::law::SecurityFact>) {
        if self.security.upgrade().is_none() { self.security = std::sync::Arc::downgrade(fact); }
    }
}

/// An attacker's share of the damage to a ship.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
struct Contribution {
    damage: f64,
    ship_type: i32,
    weapon_type: i32,
    illegal: bool,
}

#[derive(Default)]
struct State {
    pilots: HashMap<i64, Pilot>,
    /// (a, b) -> until when a may shoot b without consequence.
    engagements: HashMap<(i64, i64), i64>,
    /// Criminals CONCORD is on its way to, by response generation.
    concord: HashMap<i64, u64>,
    /// Next response generation; monotonic so a cancelled ticket can never
    /// collide with a later reservation.
    concord_next: u64,
}

fn state() -> MutexGuard<'static, State> {
    static STATE: OnceLock<Mutex<State>> = OnceLock::new();
    infinity_core::poison::lock_or_exit(STATE.get_or_init(Default::default).lock())
}

/// One reserved CONCORD response slot; the generation fences every later use.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct ConcordTicket {
    pub(super) character: i64,
    pub(super) generation: u64,
}

/// Owns a pending response until its timer runs or is discarded; the Drop
/// releases the slot only while this exact ticket is still current.
pub(super) struct PendingConcord(pub(super) ConcordTicket);

impl Drop for PendingConcord {
    fn drop(&mut self) {
        let mut st = state();
        if st.concord.get(&self.0.character) == Some(&self.0.generation) {
            st.concord.remove(&self.0.character);
        }
    }
}

/// When the pilot's weapons timer runs out, if it is running.
pub fn weapons_timer(char_id: i64) -> Option<i64> {
    let until = state().pilots.get(&char_id).map(|p| p.weapons_until)?;
    (until > filetime_now()).then_some(until)
}

fn is_criminal(char_id: i64, now: i64) -> bool {
    state().pilots.get(&char_id).is_some_and(|p| p.criminal_until > now || p.suspect_until > now)
}
/// Whether existing engagement or flags permit retaliation against a player.
pub(crate) fn retaliation_allowed(owner: i64, aggressor: i64, now: i64) -> bool {
    if owner == aggressor { return false; }
    let st = state();
    st.engagements.get(&(owner, aggressor)).is_some_and(|until| *until > now)
        || st.pilots.get(&aggressor).is_some_and(|p| p.criminal_until > now || p.suspect_until > now)
}


pub async fn security_status(db: &(impl Executor + ?Sized), char_id: i64) -> Result<f64, CallError> {
    Ok(infinity_storage::dao::characters::crimewatch::security(db, char_id).await.map_err(db_err)?.map(|(value, _)| value).unwrap_or(0.0))
}

fn system_security(world: &World, system: i64) -> f64 {
    world.sde().map.system(system).and_then(|s| s.security).unwrap_or(0.0)
}


/// Whether `system` is empire space on the client's security-class boundary:
/// any positive security. Unknown systems and missing security rows are not
/// empire space; the high-sec policy threshold does not apply here.
pub(crate) fn empire_system(sde: &infinity_sde::Sde, system: i64) -> bool {
    sde.map.system(system).and_then(|s| s.security).is_some_and(|security| security > 0.0)
}

/// Move a pilot's security status `fraction` of the way to `toward` (+10 or -10).
pub(crate) async fn shift_security<X: Send>(db: &(impl Executor + ?Sized), outbox: &mut Outbox<X>, writer: &law::SecurityWrite, char_id: i64, fraction: f64, toward: f64) -> Result<f64, CallError> {
    if writer.character() != char_id { return Err(infinity_service::call::notify_error(infinity_core::messages::crimewatch::SAFETY_UNAVAILABLE)); }
    let new = infinity_storage::dao::characters::crimewatch::shift_security(db, char_id, fraction, toward).await.map_err(db_err)?;
    outbox.notify_pilot(char_id, "OnSecurityStatusUpdate", vec![Value::Float(new)]);
    Ok(new)
}

/// Set a pilot's security status and queue the normal client notification.
pub(crate) async fn set_security<X: Send>(db: &(impl Executor + ?Sized), outbox: &mut Outbox<X>, writer: &law::SecurityWrite, char_id: i64, value: f64) -> Result<f64, CallError> {
    if writer.character() != char_id { return Err(infinity_service::call::notify_error(infinity_core::messages::crimewatch::SAFETY_UNAVAILABLE)); }
    let new = infinity_storage::dao::characters::crimewatch::set_security(db, char_id, value).await.map_err(db_err)?;
    outbox.notify_pilot(char_id, "OnSecurityStatusUpdate", vec![Value::Float(new)]);
    Ok(new)
}

/// Pilots in space in a system.
async fn pilots_in(world: &World, system: i64) -> Vec<i64> {
    world.with(system, move |s| s.pilots().filter_map(|b| b.char_id).collect()).await.unwrap_or_default()
}

fn timer(state: i64, until: Option<i64>) -> Value {
    Value::tuple([Value::Int(state), until.map(Value::Int).unwrap_or(Value::None)])
}

/// Start or refresh only the weapons timer after an accepted non-aggression action.
pub(crate) fn weapons_activate(world: &Arc<World>, character: i64) {
    timers::activate(world, character, control::TimerKind::Weapons,
        timers::natural_deadline(control::TimerKind::Weapons, filetime_now()), true);
}

/// Start only the player-interaction timer for an admitted structure theft link.
pub(crate) fn pvp_activate(world: &Arc<World>, character: i64) {
    timers::activate(world, character, control::TimerKind::Pvp,
        timers::natural_deadline(control::TimerKind::Pvp, filetime_now()), true);
}

/// The same resident schedule is evaluated for player hulls and corporation-owned assets.
fn friendly_fire_legal(source: &crate::space::combat::law::OwnerKind, target: &crate::space::combat::law::OwnerKind, now: i64) -> bool {
    use crate::space::combat::law::OwnerKind;
    let OwnerKind::Character { corporation, .. } = source else { return false; };
    let (victim_corporation, settings) = match target {
        OwnerKind::Character { corporation, friendly_fire, .. } | OwnerKind::PlayerCorporation { corporation, friendly_fire, .. } => (corporation, friendly_fire),
        _ => return false,
    };
    corporation == victim_corporation && infinity_service::corporation::is_player_corp(*corporation) && settings.effective(now)
}


/// Classify an admission without changing timers or engagements.
pub(crate) async fn classify(db: &Db, world: &Arc<World>, system: i64, attacker: i64, victim: i64) -> Result<bool, CallError> {
    if attacker == victim { return Ok(false); }
    let now = filetime_now();
    let friendly = world.with(system, move |s| {
        let inputs = |character| {
            let ship = s.pilot_ball(character)?;
            s.current_law_owner(ship.id)
        };
        inputs(attacker).zip(inputs(victim)).is_some_and(|(source, target)| friendly_fire_legal(source, target, now))
    }).await.unwrap_or(false);
    if friendly { return Ok(false); }
    let policy = &infinity_config::game().crimewatch;
    let system_sec = system_security(world, system);
    let victim_sec = security_status(db, victim).await?;
    let engaged = state().engagements.get(&(attacker, victim)).is_some_and(|until| *until > now);
    Ok(!(system_sec <= 0.0
        || is_criminal(victim, now)
        || victim_sec <= policy.outlaw_threshold
        || engaged
        || super::wars::classification::legal(db, attacker, victim, now).await?))
}
pub(crate) fn admit(source: &crate::space::combat::law::LawInputs, target: &crate::space::combat::law::LawInputs, now: i64, system_security: f64, effect: i64) -> Result<Option<crate::lua::events::combat::AcceptedOwner>, crate::space::combat_facts::Refusal> {
    let crate::space::combat::law::OwnerKind::Character { character, corporation, alliance, .. } = &source.owner else { return Ok(None); };
    if effect <= 0 { return Err(crate::space::combat_facts::Refusal::SafetyUnavailable); }
    if friendly_fire_legal(&source.owner, &target.owner, now) { return Ok(None); }
    let source_ids = [*character, *corporation, alliance.unwrap_or(0)];
    let (owner, target_ids, security, target_character) = match &target.owner {
        crate::space::combat::law::OwnerKind::Character { character: victim, corporation: victim_corporation, alliance: victim_alliance, security, .. } if *victim > 0 && victim != character => {
            (crate::lua::events::combat::AcceptedOwner::Character { character: *victim, expiry: Some(now.saturating_add(infinity_config::game().bounty.kill_right_lifetime_days.saturating_mul(infinity_core::consts::FILETIME_DAY))) }, [*victim, *victim_corporation, victim_alliance.unwrap_or(0)], security.confirmed(), Some(*victim))
        }
        crate::space::combat::law::OwnerKind::PlayerCorporation { corporation: victim_corporation, alliance: victim_alliance, .. } if *victim_corporation > 0 => {
            (crate::lua::events::combat::AcceptedOwner::Corporation { corporation: *victim_corporation }, [0, *victim_corporation, victim_alliance.unwrap_or(0)], None, None)
        }
        _ => return Ok(None),
    };
    let at_war = source.wars.iter().chain(target.wars.iter()).any(|war| war.starts_at <= now && war.finishes_at.is_none_or(|finish| finish > now) && (source_ids.contains(&war.declared_by) && target_ids.contains(&war.against) || source_ids.contains(&war.against) && target_ids.contains(&war.declared_by)));
    let st = state();
    let victim_flags = target_character.and_then(|victim| st.pilots.get(&victim)).is_some_and(|pilot| pilot.criminal_until > now || pilot.suspect_until > now);
    let published = st.pilots.get(character).map(safety::published);
    let outlaw = target_character.is_some() && security.ok_or(crate::space::combat_facts::Refusal::SafetyUnavailable)? <= infinity_config::game().crimewatch.outlaw_threshold;
    let engaged = target_character.is_some_and(|victim| st.engagements.get(&(*character, victim)).is_some_and(|until| *until > now));
    if system_security <= 0.0 || victim_flags || outlaw || engaged || at_war { return Ok(None); }
    safety::check(published.ok_or(crate::space::combat_facts::Refusal::SafetyUnavailable)??, control::SafetyLevel::None)?;
    Ok(Some(owner))
}

/// Apply an already classified admission without reclassifying it.
pub(crate) async fn apply_engagement(db: &Db, world: &Arc<World>, system: i64, attacker: i64, victim: i64, illegal: bool) -> Result<(), CallError> {
    if attacker == victim { return Ok(()); }
    let now = filetime_now();
    let policy = &infinity_config::game().crimewatch;
    let system_sec = system_security(world, system);
    let (weapons, pvp, until) = (
        timers::natural_deadline(control::TimerKind::Weapons, now),
        timers::natural_deadline(control::TimerKind::Pvp, now),
        timers::natural_deadline(control::TimerKind::Criminal, now),
    );
    let engagement = infinity_core::time::filetime_deadline_from_seconds_saturating(now, policy.engagement_secs);
    let mut spawns = [None; 4];
    let mut spawn_count = 0usize;
    let (became_criminal, ticket, engagement_spawn) = {
        let mut st = state();
        let became = illegal && st.pilots.get(&attacker).is_none_or(|pilot| pilot.criminal_until <= now);
        let mut write = |st: &mut State, char_id: i64, kind: control::TimerKind, deadline: i64| {
            if let Some(generation) = timers::write_deadline(st, char_id, kind, deadline, true, now) {
                spawns[spawn_count] = Some((char_id, kind, generation));
                spawn_count += 1;
            }
            let (event, state_code, until) = timers::notice(st, char_id, kind, now);
            world.notify_pilot(char_id, event, vec![Value::Int(state_code), until.map(Value::Int).unwrap_or(Value::None)]);
        };
        write(&mut st, attacker, control::TimerKind::Weapons, weapons);
        write(&mut st, attacker, control::TimerKind::Pvp, pvp);
        if illegal { write(&mut st, attacker, control::TimerKind::Criminal, until); }
        write(&mut st, victim, control::TimerKind::Pvp, pvp);
        let engagement_spawn = duels::begin(&mut st, world, attacker, victim, engagement, now);
        let ticket = if illegal { reserve_concord(&mut st, policy.concord_enabled, system_sec, policy.highsec_threshold, attacker).map(PendingConcord) } else { None };
        (became, ticket, engagement_spawn)
    };
    if engagement_spawn { duels::spawn_engagement(world, attacker, victim); }
    for (char_id, kind, generation) in spawns.into_iter().flatten() { timers::spawn_expiry(world, char_id, kind, generation); }
    if became_criminal { timers::announce_flag(world, attacker, None).await; }
    if let Some(ticket) = ticket { dispatch_concord(world.clone(), system, ticket, system_sec); }
    let _ = db;
    Ok(())
}

/// Reserve a CONCORD response for `character` under the already-held state
/// guard when the system qualifies and none is pending; a cancelled or
/// consumed slot can be reserved again under a fresh generation, and `None`
/// also means the generation counter is exhausted (the admission is refused
/// rather than reusing an old generation).
fn reserve_concord(st: &mut State, enabled: bool, security: f64, highsec_threshold: f64, character: i64) -> Option<ConcordTicket> {
    if !(enabled && security >= highsec_threshold) || st.concord.contains_key(&character) { return None; }
    let generation = st.concord_next;
    st.concord_next = st.concord_next.checked_add(1)?;
    st.concord.insert(character, generation);
    Some(ConcordTicket { character, generation })
}

/// Cancel the character's queued response; a new crime reserves afresh.
fn cancel_concord(character: i64) {
    state().concord.remove(&character);
}

/// Whether `ticket` is still the live reservation for its character.
fn concord_ticket_current(ticket: ConcordTicket) -> bool {
    state().concord.get(&ticket.character) == Some(&ticket.generation)
}

/// Whether an outstanding CONCORD response ticket is bound for `character`.
/// The reserved ticket is the only CONCORD authority; faction police have an
/// independent actor-owned lifecycle and never reserve this response.
pub(crate) fn concord_pursuit(character: i64) -> bool {
    state().concord.contains_key(&character)
}

/// Resolve the effective flag without hiding a still-active criminal or suspect.
fn effective_flag(pilot: &Pilot, now: i64) -> (usize, i64, Option<i64>) {
    if pilot.criminal_until > now {
        (2, CRIMINAL_TIMER, Some(pilot.criminal_until))
    } else if pilot.suspect_until > now {
        (1, SUSPECT_TIMER, Some(pilot.suspect_until))
    } else {
        (0, CRIMINAL_IDLE, None)
    }
}

/// Apply a suspect flag for a paid or owner-activated kill right.
pub async fn flag_suspect(world: &Arc<World>, char_id: i64, until: i64) {
    timers::set(world, char_id, control::TimerKind::Suspect, until, true).await;
}

/// CONCORD destroys the criminal's ship after the configured security-dependent delay.
pub(super) fn dispatch_concord(world: Arc<World>, system: i64, pending: PendingConcord, security: f64) {
    let policy = &infinity_config::game().crimewatch;
    let delay_seconds = concord_delay_seconds(security, policy.concord_base_delay_secs, policy.concord_delay_per_security_secs);
    let weak_world = Arc::downgrade(&world);
    world.schedule(system, seconds_to_ms(delay_seconds as f64), concord_response(pending, system, weak_world));
}

fn concord_delay_seconds(security: f64, base: i64, slope: i64) -> u64 {
    (base as f64 + (1.0 - security.clamp(CONCORD_MIN_SECURITY, 1.0)) * slope as f64) as u64
}

/// Whether the criminal's original ship is still piloted by them, in the same
/// combat membership generation, and not NPC-ignored; fences both the timer's
/// early admission and the final guarded application of a scheduled response.
fn concord_target_current(s: &crate::space::System, character: i64, ship: i64, generation: u64) -> bool {
    s.pilot_ball(character).is_some_and(|ball| ball.id == ship)
        && s.combat_membership_generation(ship) == Some(generation)
        && !s.npc_target_ignored(ship)
}

fn concord_response(pending: PendingConcord, system: i64, weak_world: Weak<World>) -> impl FnOnce(&mut crate::space::System) + Send + 'static {
    move |s| {
        let ticket = pending.0;
        let criminal = ticket.character;
        if !concord_ticket_current(ticket) { return; }
        let current = s.pilot_ball(criminal).and_then(|b|
            s.combat_membership_generation(b.id).map(|generation| (b.id, generation)))
            .filter(|&(ship, generation)| concord_target_current(s, criminal, ship, generation));
        if let Some((ship, generation)) = current {
            s.defer(async move {
                // The reservation stays held until the deferred apply resolves;
                // a cancelled ticket can never reach the guarded loss below.
                let _pending = pending;
                if let Some(world) = weak_world.upgrade() {
                    match super::combat::damage::apply_damage_guarded(world.db(), &world, system, ship, [0.0; 4], super::combat::damage::DamageSource { force_origin: Some(infinity_service::facts::FactOrigin::Natural), ..Default::default() }, true,
                        move |s| concord_ticket_current(ticket) && concord_target_current(s, criminal, ship, generation)).await {
                        Ok(Some(outcome)) if outcome.lethal => world.notify_pilot(criminal, "OnRemoteMessage", vec![Value::str(messages::MSG_CUSTOM_NOTIFY), Value::dict([("notify", Value::unicode(messages::CONCORD_DESTROYED_SHIP_FOR_CRIME))])]),
                        Ok(_) => {},
                        Err(error) => warn!(target: "infinity_server::services::crimewatch", "crimewatch: CONCORD ship loss failed: {error:?}"),
                    }
                }
            });
        }
    }
}

/// One physical item in a kill report. Children are the client's supported
/// single nested presentation level, not a recursive inventory authority.
pub struct LostItem {
    pub type_id: i32,
    pub flag: i32,
    pub singleton: bool,
    pub dropped: i64,
    pub destroyed: i64,
    pub contents: Vec<LostItem>,
}
pub type Lost = Vec<LostItem>;

/// Write the killmail and penalties in the same transaction as the loss.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn ship_lost_in<X: Send>(
    ex: &(impl Executor + ?Sized), outbox: &mut Outbox<X>, prices: &infinity_sde::prices::Prices,
    system: i64, victim: i64, victim_corp: i64, ship: i64, ship_type: i32, items: &Lost,
    source: &super::combat::damage::DamageSource, now: i64,
    contributions: &[crate::space::combat::ContributionEntry],
    writers: &[law::SecurityWrite], destroyed_value: f64,
) -> Result<(i64, f64, HashMap<i32, f64>, i64, Vec<(i64, f64)>), CallError> {
    let mut attackers = loss_attackers(contributions, now);
    write_killmail(ex, outbox, prices, system, victim, victim_corp, ship_type, items, &mut attackers, now, Some(ship), source, writers, destroyed_value, false).await
}

fn loss_attackers(contributions: &[crate::space::combat::ContributionEntry], now: i64) -> Vec<(i64, Contribution)> {
    let window = infinity_config::game().crimewatch.killmail_attacker_window_secs.saturating_mul(FILETIME_SECOND);
    let cutoff = now.saturating_sub(window);
    contributions.iter().filter(|r| r.last_damage_at >= cutoff).map(|r| (r.attacker_id, Contribution {
        damage: r.damage, ship_type: r.source_ship_type.unwrap_or(0),
        weapon_type: r.weapon_type_id.unwrap_or(0), illegal: r.illegal,
    })).collect()
}

/// Write the same report representation for an unpiloted asset without
/// applying player-death awards, notifications or bounty consequences.
pub(crate) async fn asset_lost_in<X: Send>(
    ex: &(impl Executor + ?Sized), outbox: &mut Outbox<X>, prices: &infinity_sde::prices::Prices,
    system: i64, owner: i64, corporation: i64, ship: i64, ship_type: i32, items: &Lost,
    source: &super::combat::damage::DamageSource, now: i64,
    contributions: &[crate::space::combat::ContributionEntry],
) -> Result<i64, CallError> {
    let mut attackers = loss_attackers(contributions, now);
    Ok(write_killmail(ex, outbox, prices, system, owner, corporation, ship_type, items,
        &mut attackers, now, Some(ship), source, &[], 0.0, true).await?.0)
}

#[allow(clippy::too_many_arguments)]
async fn write_killmail<X: Send>(
    db: &(impl Executor + ?Sized), outbox: &mut Outbox<X>, prices: &infinity_sde::prices::Prices,
    system: i64, victim: i64, victim_corp: i64, ship_type: i32, items: &Lost,
    attackers: &mut [(i64, Contribution)], now: i64, victim_item_id: Option<i64>,
    source: &super::combat::damage::DamageSource,
    writers: &[law::SecurityWrite], destroyed_value: f64, unpiloted: bool,
) -> Result<(i64, f64, HashMap<i32, f64>, i64, Vec<(i64, f64)>), CallError> {
    let final_blow = source.attacker_id.and_then(|id| attackers.iter().find(|(ch, _)| *ch == id).cloned());
    let mut blob = String::from("<doc><attackers>");
    let mut affiliations = Vec::with_capacity(attackers.len());
    for (char_id, c) in attackers.iter() {
        let info = infinity_storage::dao::corporations::roles::info(db, *char_id).await.map_err(db_err)?;
        let corp = info.as_ref().map(|info| info.corporation_id).unwrap_or(0);
        if let Some(info) = info {
            affiliations.push(super::wars::classification::Affiliation {
                character: *char_id, corporation: info.corporation_id, alliance: info.alliance_id,
            });
        }
        let sec = security_status(db, *char_id).await?;
        blob += &format!("<a c={char_id} r={corp} s={} w={} d={} t={sec:.1} />", c.ship_type, c.weapon_type, c.damage.round() as i64);
    }
    blob += "</attackers><items>";
    for item in items {
        let header = |item: &LostItem| format!("<i t={} f={} s={} d={} x={}",
            item.type_id, item.flag, item.singleton as i32, item.dropped, item.destroyed);
        blob += &header(item);
        if item.contents.is_empty() { blob += " />"; } else {
            blob += ">";
            for child in &item.contents { blob += &header(child); blob += " />"; }
            blob += "</i>";
        }
    }
    blob += "</items></doc>";
    let (price, isk_lost) = {
        let mut price: HashMap<i32, f64> = HashMap::with_capacity(items.len() + 1);
        if let Some(row) = prices.get(ship_type) { price.insert(ship_type, row.average); }
        let mut value = 0.0;
        for item in items {
            for item in std::iter::once(item).chain(item.contents.iter()) {
                if let Some(row) = prices.get(item.type_id) { price.insert(item.type_id, row.average); }
                value += price.get(&item.type_id).copied().unwrap_or(0.0)
                    * (item.dropped as f64 + item.destroyed as f64);
            }
        }
        let isk_lost = price.get(&ship_type).copied().unwrap_or(0.0) + value;
        (price, isk_lost)
    };
    let observed_at = infinity_core::time::filetime_now();
    let damage_taken: f64 = attackers.iter().map(|(_, c)| c.damage).sum();
    let final_char = source.attacker_id;
    let final_damage = final_blow.as_ref().map_or(0.0, |(_, c)| c.damage);
    let final_corp = affiliations.iter().find(|a| Some(a.character) == final_char).map(|a| a.corporation);
    let final_alliance = affiliations.iter().find(|a| Some(a.character) == final_char).and_then(|a| a.alliance);
    let victim_alliance = infinity_storage::dao::alliances::corporation_membership(db, victim_corp).await.map_err(db_err)?.map(|membership| membership.alliance);
    let final_sec = match final_char {
        Some(ch) => security_status(db, ch).await?,
        None => 0.0,
    };
    let involved: Vec<i64> = attackers.iter().map(|(ch, _)| *ch).collect();
    let kill_id = infinity_storage::dao::killmails::insert(db, &infinity_storage::dao::killmails::NewKillmail {
        now, system, victim, victim_item_id, victim_corp, victim_alliance, ship_type, damage_taken, final_char, final_corp, final_alliance,
        final_ship_type: source.source_ship_type.unwrap_or(0), final_weapon_type: source.weapon_type_id.unwrap_or(0), final_damage,
        final_sec, isk_lost, involved: &involved, blob: &blob,
        report_kind: if unpiloted { infinity_storage::dao::killmails::REPORT_UNPILOTED_ASSET } else { infinity_storage::dao::killmails::REPORT_PILOTED },
        victim_character_id: if unpiloted { None } else { Some(victim) },
    }).await.map_err(db_err)?;
    if unpiloted { return Ok((kill_id, isk_lost, price, observed_at, Vec::new())); }
    super::map::events::player_lost(db, kill_id, system, ship_type == infinity_core::consts::TYPE_CAPSULE, now).await?;
    super::wars::classification::index(db, kill_id, victim_corp, victim_alliance, &affiliations, now).await?;
    infinity_economy::bounty::rights::consume(db, outbox, victim, now).await?;
    if let Some(final_char) = final_char {
        super::bounty::payout::schedule(db, infinity_economy::bounty::Payload {
            killmail_id: kill_id, victim, victim_corp, ship_type, final_char, isk_lost: destroyed_value,
        }, now).await?;
    }

    // Kill reports (notificationconst groupWar): the victim's, and the final blow's.
    infinity_service::notifications::post(db, outbox, victim, NOTIFICATION_KILL_REPORT_VICTIM, NOTIFICATION_GROUP_WAR, victim, &format!("{{killMailHash: '', killMailID: {kill_id}}}"))
        .await?;
    if let Some(killer) = final_char {
        let data = format!("{{killMailHash: '', killMailID: {kill_id}, victimID: {victim}, victimShipTypeID: {ship_type}}}");
        infinity_service::notifications::post(db, outbox, killer, NOTIFICATION_KILL_REPORT_FINAL_BLOW, NOTIFICATION_GROUP_WAR, victim, &data).await?;
    }
    attackers.sort_unstable_by_key(|(char_id, _)| *char_id);
    let mut shifted = Vec::new();
    for (char_id, c) in attackers {
        if c.illegal {
            let writer = writers.iter().find(|writer| writer.character() == *char_id)
                .ok_or_else(|| infinity_service::call::notify_error(infinity_core::messages::crimewatch::SAFETY_UNAVAILABLE))?;
            shifted.push((*char_id, shift_security(db, outbox, writer, *char_id, infinity_config::game().crimewatch.security_loss_kill, -10.0).await?));
        }
    }
    Ok((kill_id, isk_lost, price, observed_at, shifted))
}

/// Settle one character's mixed NPC security gain in the caller's transaction:
/// legacy kills use this process's validated rate, already accepted new gain
/// stays frozen, and the result is one security UPDATE and notice.
pub(crate) async fn settle_npc_gain<X: Send>(
    ex: &(impl Executor + ?Sized), outbox: &mut Outbox<X>, writer: &law::SecurityWrite, character: i64,
    total_count: u64, legacy_count: u64, new_gain: crate::npc_security::SecurityGain,
) -> Result<Option<f64>, CallError> {
    if total_count == 0 { return Ok(None); }
    if legacy_count > total_count {
        return Err(CallError::Internal(anyhow::anyhow!("npc bounty legacy count exceeds its total")));
    }
    let legacy = crate::npc_security::SecurityGain::for_legacy(
        infinity_config::game().crimewatch.security_gain_npc_kill, legacy_count);
    Ok(Some(shift_security(ex, outbox, writer, character, legacy.merge(new_gain).fraction(), 10.0).await?))
}




pub async fn dispatch(c: &mut Client, call: &Call<'_>) -> Option<CallResult> {
    match call.service {
        "crimewatch" => crimewatch::dispatch(c, call).await,
        "corpRegistry" => corp_registry::dispatch(c, call).await,
        "warStatisticMgr" => war_statistic_mgr::dispatch(c, call).await,
        _ => None,
    }
}

#[cfg(all(test, feature = "tests-combat"))] mod tests;
