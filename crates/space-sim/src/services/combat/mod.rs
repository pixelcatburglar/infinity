//! Targeting, ammunition, weapon groups and weapons fire.
//!
//! The client runs its own dogma for the active ship (clientDogmaLocation) and asks the
//! server through the bound dogmaIM: `AddTarget` (targetMgr._LockTarget), `LoadAmmo` /
//! `UnloadAmmo`, `LinkWeapons`..., and `Activate` / `Deactivate` (godma). The server
//! answers with notifications: `OnTarget`, `OnModuleAttributeChanges` (charge quantities
//! of the (shipID, flagID, typeID) charge sublocation), `OnGodmaShipEffect` (cycle
//! start/stop), `OnDamageMessage`, and destiny events for everyone in the system
//! (`OnSpecialFX`, `OnDamageStateChange`, missiles, `TerminalPlayDestructionEffect`).
//!
//! Weapons use their effective attributes (services::fit: skills, hull bonuses, damage
//! mods, charges): turret hit chance from optimal/falloff with a random hit quality,
//! missiles from flight range and explosion radius vs. signature, applied through shield,
//! armor and structure with their resonances. Every cycle draws capacitor (recharging on
//! the game's curve), reloading takes the module's reload time in space, and spawned NPCs
//! (spawn_npc) engage their mission runner and whoever shoots them: orbit, lock, shoot back
//! and repair themselves; a pilot's ship can be destroyed. Active modules apply their effects
//! (hardeners through fit, propulsion speed via queued destiny commands, repairers each cycle), and a kill
//! pays the NPC's bounty and leaves a wreck with loot.
//! NPC effects, charge dimensions and wreck mappings come from immutable SDE datasets;
//! NPC projected effects use SDE effect kinds and duration attributes, with
//! actor-owned cycles and the shared projected-effect evaluator.
//! loot prices come from `game.retail_prices` and static eligibility is applied before sampling.
//! Target locks, reloads, module cycles, pulses and missile impacts use system
//! actor timers. Database-backed effects run on deferred workers outside the actor.
//! Targeting and weapon range decisions use positions sampled together by the system actor;
//! wrecks and ejected pilots use the position sampled when their ball is destroyed.
//! Reload reservations survive interruptions and return to their original source on startup;
//! reload timers remain memory-only and are not resumed.
//! Dropped cycle owners release their own in-memory activation markers without notifications.
//! Reset clears a pilot's targets and pending locks and stops only that pilot's modules.
//! Explicit lock removal also removes the matching outgoing projected effects.
//! The shared incoming-targeter query combines player locks and NPC hostiles as ball IDs.
//! Space condition, fitted defenses and contributions live in their owning system actor.
//! Dirty persistent conditions are checkpointed in batches; squadron member shields and
//! slot resources share one fenced checkpoint. Capacitor and in-flight effects remain runtime-only.
//! Removed or transitioning balls reject ordinary mutation, and loss publication follows
//! durable settlement. Persistent unpiloted hulls use the same actor condition; their
//! destruction removes inventory without wrecks, payouts or pilot consequences.
//! Missiles in flight use a temporary, nonpersistent ID namespace.
//! LoadAmmo accepts an owned active or assembled docked fitting ship and owned charge
//! stacks in its holds, the current hangar, or a directly held singleton container.
//! eve/client/script/dogma/clientDogmaLocation.py:980-1001,1072 forwards the actual
//! source location; eve/client/script/ui/shared/fittingScreen/tryFit.py:187-223 and
//! eve/client/script/ui/shared/fitting/fittingUtil.py:226-237 accept inventory sources.
//! eve/client/script/dogma/clientDogmaLocation.py:91-120 offers singleton charges
//! through `LoadChargesToModule` as well as stacked charges.
//! eve/common/script/util/inventoryFlagsCommon.py:9-15,53-60,217-226 describes cargo,
//! fleet and ammo holds. Remote, foreign and recursively nested containers are unsupported.
//! Wire charge stack quantities in notifications and the charge cache are
//! projected to the client display limit; stored module_charges stay exact.
//! A narrow GM adapter (admin) lets `/suicide` destroy the caller's live ship
//! through the guarded damage path; it holds no combat state of its own.

pub(crate) mod capacity;
pub(crate) mod safe_logoff;
use infinity_storage::dao::items::loading::{Item, ItemQuery};
use infinity_service::items::load_items;
use infinity_service::items::notify_item_removed; use infinity_service::items::notify_item_change;
use infinity_storage::dao::items::quantities::{self, QuantityChange};
use super::fit::{Fit};
use infinity_dogma::Key;
use super::{rand01}; use infinity_service::call::{db_err, notify_error, user_error, value_id_list, Call, CallError, CallResult};
use infinity_service::identity::Identity;
use crate::client::{Client};
use infinity_core::time::filetime_now;
use infinity_core::consts::{dogma::ATTR_ARMOR_DAMAGE, dogma::ATTR_CAPACITOR_CAPACITY, dogma::ATTR_CAPACITY, dogma::ATTR_CHARGE, dogma::ATTR_EXPLOSION_DELAY, dogma::ATTR_HULL_DAMAGE, dogma::ATTR_MAX_RANGE, dogma::ATTR_MAX_VELOCITY, dogma::ATTR_QUANTITY, dogma::ATTR_SHIELD_CAPACITY, dogma::ATTR_SHIELD_CHARGE, dogma::ATTR_SIGNATURE_RADIUS, dogma::ATTR_STRUCTURE_HP, dogma::ATTR_FALLOFF, dogma::ATTR_AOE_CLOUD_SIZE, dogma::ATTR_MISSILE_DAMAGE_MULTIPLIER, CATEGORY_CHARGE, DAMAGE_TYPE_COUNT, FILETIME_SECOND, FLAG_CARGO, FLAG_HANGAR, IX_FLAG, IX_LOCATION_ID, IX_STACK_SIZE};
use infinity_core::consts::{FLAG_FLEET_HANGAR, FLAG_SPECIALIZED_AMMO_HOLD};
use infinity_core::consts::{dogma::ATTR_DAMAGE_MULTIPLIER, dogma::ATTR_RATE_OF_FIRE, dogma::ATTR_EM_DAMAGE, dogma::ATTR_THERMAL_DAMAGE, dogma::ATTR_KINETIC_DAMAGE, dogma::ATTR_EXPLOSIVE_DAMAGE};
use infinity_core::consts::{dogma::ATTR_ARMOR_HP, dogma::ATTR_SHIELD_EM_DAMAGE_RESONANCE, dogma::ATTR_SHIELD_THERMAL_DAMAGE_RESONANCE, dogma::ATTR_SHIELD_KINETIC_DAMAGE_RESONANCE, dogma::ATTR_SHIELD_EXPLOSIVE_DAMAGE_RESONANCE, dogma::ATTR_ARMOR_EM_DAMAGE_RESONANCE, dogma::ATTR_ARMOR_THERMAL_DAMAGE_RESONANCE, dogma::ATTR_ARMOR_KINETIC_DAMAGE_RESONANCE, dogma::ATTR_ARMOR_EXPLOSIVE_DAMAGE_RESONANCE, dogma::ATTR_STRUCTURE_EM_DAMAGE_RESONANCE, dogma::ATTR_STRUCTURE_THERMAL_DAMAGE_RESONANCE, dogma::ATTR_STRUCTURE_KINETIC_DAMAGE_RESONANCE, dogma::ATTR_STRUCTURE_EXPLOSIVE_DAMAGE_RESONANCE, dogma::ATTR_SCAN_RESOLUTION, dogma::ATTR_MAX_TARGET_RANGE, dogma::ATTR_MAX_LOCKED_TARGETS, dogma::ATTR_RECHARGE_RATE, dogma::ATTR_SHIELD_RECHARGE_RATE, dogma::ATTR_RELOAD_TIME, dogma::ATTR_NEXT_ACTIVATION_TIME, dogma::ATTR_ENTITY_FLY_RANGE, dogma::ATTR_ENTITY_ATTACK_RANGE, dogma::ATTR_ENTITY_MISSILE_TYPE, dogma::ATTR_ENTITY_KILL_BOUNTY, dogma::ATTR_ENTITY_SHIELD_BOOST_AMOUNT, dogma::ATTR_ENTITY_SHIELD_BOOST_DURATION, dogma::ATTR_ENTITY_ARMOR_REPAIR_AMOUNT, dogma::ATTR_ENTITY_ARMOR_REPAIR_DURATION};
use crate::db::Db;
use infinity_storage::Executor;
use crate::db::outbox::Outbox;
use infinity_core::messages;
use infinity_sde::Sde;
use crate::space::{dist, lock_time_ms, metres_to_km, Ball, NotifyTx, NpcAction, NpcBrain, NpcConfig, NpcEffects, NpcFuture, World};
use crate::space::combat::ActorConditionSnapshot;
use marshal::Value;
use self::groups_health::restored_condition;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use tracing::{debug, info, warn};

const HI_SLOTS: std::ops::RangeInclusive<i32> = 27..=34;
pub(super) const ATTR_DAMAGE: [i32; 4] = [ATTR_EM_DAMAGE, ATTR_THERMAL_DAMAGE, ATTR_KINETIC_DAMAGE, ATTR_EXPLOSIVE_DAMAGE];
const ATTR_HP: [i32; 3] = [ATTR_SHIELD_CAPACITY, ATTR_ARMOR_HP, ATTR_STRUCTURE_HP];
const ATTR_RESONANCE: [[i32; 4]; 3] = [
    [ATTR_SHIELD_EM_DAMAGE_RESONANCE, ATTR_SHIELD_THERMAL_DAMAGE_RESONANCE, ATTR_SHIELD_KINETIC_DAMAGE_RESONANCE, ATTR_SHIELD_EXPLOSIVE_DAMAGE_RESONANCE],
    [ATTR_ARMOR_EM_DAMAGE_RESONANCE, ATTR_ARMOR_THERMAL_DAMAGE_RESONANCE, ATTR_ARMOR_KINETIC_DAMAGE_RESONANCE, ATTR_ARMOR_EXPLOSIVE_DAMAGE_RESONANCE],
    [ATTR_STRUCTURE_EM_DAMAGE_RESONANCE, ATTR_STRUCTURE_THERMAL_DAMAGE_RESONANCE, ATTR_STRUCTURE_KINETIC_DAMAGE_RESONANCE, ATTR_STRUCTURE_EXPLOSIVE_DAMAGE_RESONANCE],
];

/// Existing server reload fallback when dogma has no reload time.
const DEFAULT_RELOAD_MS: f64 = 10_000.0;
/// Server fallback missile velocity in metres per second when NPC charge dogma is missing it.
const NPC_MISSILE_VELOCITY_MPS: f64 = 3_000.0;
/// Server fallback missile flight time in milliseconds when NPC charge dogma is missing it.
const NPC_MISSILE_FLIGHT_MS: f64 = 5_000.0;
/// Server fallback explosion radius in metres when NPC charge dogma is missing it.
const NPC_MISSILE_EXPLOSION_RADIUS_METRES: f64 = 40.0;
/// Server policy for NPC turret reach beyond optimal, in multiples of falloff.
const NPC_TURRET_REACH_FALLOFF_MULTIPLIER: f64 = 3.0;
static NEXT_LOCK: AtomicU64 = AtomicU64::new(1);

// ---------------------------------------------------------------- state


pub(super) struct ActiveModule {
    pub(super) char_id: i64,
    pub(super) stop: Arc<AtomicBool>,
    pub(super) forced_inactive: bool,
}

/// Runtime record of one tracked module activation, keyed by module item
/// ID: duration-bounded consumers, ship modes, micro jumps, ship cynos and portals.
/// `services::effects::active_cycle` owns the transitions; the records are
/// memory-only and are cleared on server restart.
pub(super) enum ActiveCycle {
    /// Registered activation not yet accepted by its actor; carries no bonus,
    /// effect animation or cooldown.
    Pending {
        /// The activation's generation token, shared with `State::active`.
        generation: Arc<AtomicBool>,
        /// The hull the module is fitted on.
        ship: i64,
        /// The SDE effect ID the activation registered.
        effect: i64,
    },
    /// Accepted activation applying its module modifier until the nominal end.
    Running {
        /// The activation's generation token, shared with `State::active`.
        generation: Arc<AtomicBool>,
        /// The pilot that activated the module.
        owner: i64,
        /// The hull the module is fitted on.
        ship: i64,
        /// The SDE effect ID the activation runs.
        effect: i64,
        /// The hull's combat membership generation bound at acceptance; the
        /// shared terminal applies only to this original incarnation.
        membership: u64,
        /// Actor time in milliseconds when the activation was accepted; the
        /// effect's interval is [start, start + duration).
        start: i64,
        /// Frozen fitted effect duration in milliseconds.
        duration_ms: f64,
        /// Frozen module reactivation delay in milliseconds, read from the
        /// resident fit at acceptance.
        delay_ms: i64,
        /// Activation repeat after the module's disallowRepeatingActivation.
        repeat: i64,
        /// Ship field born from this accepted generation, retired by its terminal.
        cyno: Option<crate::services::effects::cyno::Field>,
        /// Remote bridge binding owned only by this paid Running generation.
        bridge: Option<crate::services::effects::bridge::Binding>,
    },
    /// Terminal stop recorded; reactivation is refused until the deadline.
    Cooling {
        /// Actor time in milliseconds when the terminal stop happened.
        stopped: i64,
        /// Actor time in milliseconds when reactivation becomes legal again.
        deadline: i64,
    },
}

/// A lock attempt in progress. `ui_owner` holds the originating connection of
/// an attempt the client's targeting UI waits on; internal attempts carry none.
/// `committed` distinguishes a recloner-protected attempt reserved before its
/// durable consume from one whose timer may complete.
struct PendingLock {
    attempt: u64,
    ui_owner: Option<NotifyTx>,
    committed: bool,
}


#[derive(Default)]
pub(super) struct State {
    /// charID -> locked targets
    targets: HashMap<i64, HashSet<i64>>,
    /// (charID, targetID) -> pending lock attempt and its origin
    locking: HashMap<(i64, i64), PendingLock>,
    /// shipID -> independent jammer identities and their deadlines.
    jammed: HashMap<i64, HashMap<(i64, i64), jamming::Jam>>,
    /// Announced locks, with source ship and target pilot for symmetric loss notices.
    announced_locks: HashMap<(i64, i64), (i64, i64)>,
    /// moduleID -> owner and stop flag of its running cycle
    pub(super) active: HashMap<i64, ActiveModule>,
    pub(super) recloner_candidates: HashMap<i64, Vec<std::sync::Weak<crate::space::recloner::CandidateDecision>>>,
    /// Most recent activation, retained to invalidate deferred propulsion updates.
    pub(super) activation_generation: HashMap<i64, Arc<AtomicBool>>,
    /// shipID -> (capacitor level, FILETIME it was measured)
    capacitor: HashMap<i64, (f64, i64)>,
    /// moduleID -> FILETIME its reload finishes
    pub(super) reloading: HashMap<i64, i64>,
    /// moduleID -> duration-bounded activation record (services::effects::active_cycle)
    pub(super) active_cycles: HashMap<i64, ActiveCycle>,
    /// (cooling deadline ms, moduleID): ordered expiry index for cooling records.
    pub(super) cycle_deadlines: BTreeSet<(i64, i64)>,
}

impl State {
    pub(super) fn veto_recloner_candidates(&mut self, module: i64) {
        if let Some(candidates) = self.recloner_candidates.remove(&module) {
            for candidate in candidates.into_iter().filter_map(|candidate| candidate.upgrade()) { candidate.veto(); }
        }
    }

    fn reset_character(&mut self, char_id: i64) {
        self.targets.remove(&char_id);
        self.locking.retain(|&(ch, target), lock| {
            if ch == char_id { publish_pending_failure(ch, target, lock); false } else { true }
        });
        let modules: Vec<i64> = self.active.iter().filter_map(|(&module, active)| (active.char_id == char_id).then_some(module)).collect();
        for module in modules {
            self.veto_recloner_candidates(module);
            if let Some(active) = self.active.get(&module) { active.stop.store(true, Ordering::Relaxed); }
        }
    }
}

/// Modules currently running their activation effect (services::fit applies them).
/// A duration-bounded activation still pending acceptance carries no bonus.
pub fn active_modules() -> HashSet<i64> {
    let st = state();
    st.active.iter().filter_map(|(&id, active)| {
        if active.forced_inactive { return None; }
        if matches!(st.active_cycles.get(&id), Some(ActiveCycle::Pending { .. })) { return None; }
        Some(id)
    }).collect()
}

pub(super) fn state() -> MutexGuard<'static, State> {
    static STATE: OnceLock<Mutex<State>> = OnceLock::new();
    infinity_core::poison::lock_or_exit(STATE.get_or_init(Default::default).lock())
}

/// What a cycle task needs once the call that started it has returned.
#[derive(Clone)]
pub(crate) struct Ctx {
    pub(super) db: Db,
    pub(super) world: Arc<World>,
    pub(super) notify: NotifyTx,
    pub(super) char_id: i64,
    pub(super) ship_id: i64,
    pub(super) system_id: i64,
}

impl Ctx {
    pub(crate) fn from_identity(identity: &Identity, db: &Db, world: &Arc<World>, space_system: Option<i64>, sender: NotifyTx) -> Option<Self> {
        if identity.char_id == 0 { return None; }
        Some(Self {
            db: db.clone(),
            world: world.clone(),
            notify: sender,
            char_id: identity.char_id,
            ship_id: identity.ship_id?,
            system_id: space_system?,
        })
    }

    pub(super) fn notify(&self, event: &str, args: Vec<Value>) {
        let _ = self.notify.send((event.to_string(), args));
    }
}

pub(super) fn ctx(c: &Client) -> Option<Ctx> {
    Ctx::from_identity(&Identity::from_session(&c.session), &c.db, &c.world, c.session.int("solarsystemid"), c.notify_tx.clone())
}


pub(super) fn attr(sde: &Sde, type_id: i32, id: i32, default: f64) -> f64 {
    sde.types.attribute(type_id, id).unwrap_or(default)
}

/// Stop everything a character was doing in space (docking, jumping, logging off).
pub fn reset(c: &Client) {
    let Some(char_id) = c.session.int("charid") else { return };
    reset_pilot(&c.world, char_id, c.session.int("solarsystemid").zip(c.session.int("shipid")));
}

pub(crate) fn reset_pilot(world: &crate::space::World, char_id: i64, space_ship: Option<(i64, i64)>) {
    super::effects::heat::paste::settle_character(world, char_id);
    super::effects::heat::clear_character(char_id);
    clear_character_locks(world, char_id);
    state().reset_character(char_id);
    if let Some((system, ship)) = space_ship {
        world.post(system, move |s| {
            jamming::clear(s, ship);
            s.remove_projections_from(ship);
            super::effects::active_cycle::ship_departure(s, ship);
        });
    }
}


pub(in crate::services) mod reload_recovery;
pub use reload_recovery::recover_pending_reloads;
mod charge_reservations;
pub(crate) mod targeting_charges;
pub(crate) mod jamming;
use targeting_charges::*;
pub(crate) mod banks;
pub(crate) mod groups_health;
pub(crate) mod unpiloted;
pub(crate) mod loaded;
#[cfg(all(test, feature = "tests-combat"))] #[path = "drone_health/tests.rs"] mod drone_health_tests;
pub(crate) mod damage;
pub(crate) mod fighter_loss;
use groups_health::*;
use infinity_service::notifications::attribute_change;
pub(crate) mod npc;
pub(crate) mod admin;
use npc::*;

/// `OnModuleAttributeChanges` for a charge sublocation's stack quantity;
/// wire new/old values are projected to the client display limit.
pub(crate) fn quantity_change(owner: i64, ship: i64, flag: i32, type_id: i32, new: i64, old: i64) -> Value {
    let cap = infinity_service::items::cap_client_quantity;
    Value::list([attribute_change(owner, charge_key(ship, flag, type_id), ATTR_QUANTITY, Value::Int(cap(new)), Value::Int(cap(old)))])
}

/// Shield charge and armor/hull damage wire values, in client attribute order.
fn health_changes(owner: i64, item: i64, new: [f64; 3], old: [f64; 3]) -> Vec<Value> {
    vec![
        attribute_change(owner, Value::Int(item), ATTR_SHIELD_CHARGE, Value::Float(new[0]), Value::Float(old[0])),
        attribute_change(owner, Value::Int(item), ATTR_ARMOR_DAMAGE, Value::Float(new[1]), Value::Float(old[1])),
        attribute_change(owner, Value::Int(item), ATTR_HULL_DAMAGE, Value::Float(new[2]), Value::Float(old[2])),
    ]
}

pub async fn flag_quantities(c: &Client, ship: i64) -> Result<(Value, Vec<Value>), CallError> {
    let rows = loaded::rows(&c.db, &c.world, c.session.int("solarsystemid"), ship).await?;
    let header = marshal::DbRowDescriptor::new([
        ("locationID", marshal::DbType::I8),
        ("flagID", marshal::DbType::I2),
        ("typeID", marshal::DbType::I4),
        ("quantity", marshal::DbType::I8),
    ]);
    let mut by_flag = Vec::new();
    let mut keys = Vec::new();
    for r in &rows {
        let (flag, type_id, qty) = (r.flag_id, r.type_id, r.quantity);
        by_flag.push((
            Value::Int(flag as i64),
            header.row(&[Value::Int(ship), Value::Int(flag as i64), Value::Int(type_id as i64), Value::Int(infinity_service::items::cap_client_quantity(qty))]),
        ));
        keys.push(charge_key(ship, flag, type_id));
    }
    let cache = if by_flag.is_empty() { Value::Dict(vec![]) } else { Value::Dict(vec![(Value::Int(ship), Value::Dict(by_flag))]) };
    Ok((cache, keys))
}

pub async fn banks(db: &(impl Executor + ?Sized), ship: i64) -> Result<Value, CallError> {
    let rows = infinity_storage::dao::items::charges::banks(db, ship).await.map_err(db_err)?;
    Ok(banks::wire_rows(rows.into_iter().map(|row| (row.master_id, row.slave_id))))
}

pub(crate) async fn targeters(world: &World, system: i64, ship: i64) -> Vec<i64> {
    let incoming = targeters_of(ship);
    let candidates = world.with(system, move |s| {
        let mut candidates = s.hostiles_targeting(ship);
        candidates.extend(incoming.into_iter().filter_map(|pilot| s.pilot_ball(pilot).map(|ball| ball.id)));
        candidates.sort_unstable();
        candidates.dedup();
        candidates
    }).await.unwrap_or_default();
    candidates
}


pub(crate) async fn checkpoint_squadron_members(ex: &(impl Executor + ?Sized), item: i64, generation: i64,
    entry: &crate::space::combat::squadron::Entry,
    writes: &[crate::space::combat::squadron::MemberWrite]) -> Result<(bool, Vec<crate::space::combat::squadron::SavedMember>), CallError> {
    use infinity_storage::dao::fighters::{abilities, members};
    let refuse = || CallError::Internal(anyhow::anyhow!("contradictory fighter checkpoint resources"));
    if writes.is_empty() || writes.iter().any(|row| row.roster_generation != generation)
        || entry.roster_generation != generation {
        return Ok((false, Vec::new()));
    }
    let Some(header) = infinity_storage::dao::fighters::read(ex, item).await.map_err(db_err)? else { return Ok((false, Vec::new())); };
    if header.roster_generation != generation || header.control_epoch != entry.control_epoch
        || header.revision != entry.squadron_revision { return Ok((false, Vec::new())); }
    let roster = members::lock_roster(ex, item, generation).await.map_err(db_err)?;
    let fences = abilities::lock_fences(ex, item).await.map_err(db_err)?;
    let states = abilities::member_states(ex, item, generation).await.map_err(db_err)?;
    if fences.len() != entry.slots.len() { return Ok((false, Vec::new())); }
    for (index, definition) in entry.slots.iter().enumerate() {
        let slot = usize::try_from(definition.slot).map_err(|_| refuse())?;
        if slot >= entry.fences.len() || entry.slots[..index].iter().any(|other| other.slot == definition.slot)
            || !fences.iter().any(|f| f.slot == definition.slot && Some((f.incarnation, f.revision)) == entry.fences[slot]) {
            return Ok((false, Vec::new()));
        }
    }
    let mut ordered: Vec<_> = writes.iter().collect();
    ordered.sort_by_key(|row| row.ordinal);
    let mut saved = Vec::with_capacity(ordered.len());
    for row in ordered.iter().copied() {
        let Some(member) = roster.iter().find(|member| member.ordinal == i32::from(row.ordinal)
            && member.member_incarnation == row.incarnation) else { continue };
        if ordered.iter().filter(|other| other.ordinal == row.ordinal || other.incarnation == row.incarnation).count() != 1 { continue; }
        let valid = row.slots.iter().enumerate().all(|(slot, resource)| {
            let definition = entry.slots.iter().find(|definition| usize::try_from(definition.slot).ok() == Some(slot));
            match (definition, resource) {
                (None, None) => true,
                (Some(definition), Some(resource)) => {
                    crate::space::fighters::resources::project_slot(definition, std::iter::once(resource), 0).is_ok()
                        && states.iter().filter(|state| state.member_incarnation == row.incarnation && state.slot == definition.slot).count() == 1
                }
                _ => false,
            }
        });
        if !valid || states.iter().filter(|state| state.member_incarnation == row.incarnation).count() != entry.slots.len() { continue; }
        if member.checkpoint_revision != row.expected_revision {
            let matches = row.expected_revision.checked_add(1) == Some(member.checkpoint_revision)
                && member.shield == row.shield
                && !infinity_storage::dao::fighters::losses::settled(ex, item, generation, row.incarnation).await.map_err(db_err)?
                && entry.slots.iter().all(|definition| {
                    row.slots[definition.slot as usize].as_ref().is_some_and(|resource|
                        states.iter().any(|state| state.member_incarnation == row.incarnation && state.slot == definition.slot
                            && state.remaining == resource.remaining
                            && state.cooldown_start == resource.cooldown.map(|value| value.started_at)
                            && state.cooldown_end == resource.cooldown.map(|value| value.ends_at)))
                });
            if matches {
                saved.push(crate::space::combat::squadron::SavedMember {
                    roster_generation: row.roster_generation, ordinal: row.ordinal, incarnation: row.incarnation,
                    expected_revision: row.expected_revision, revision: member.checkpoint_revision, shield: row.shield, slots: row.slots,
                });
            }
            continue;
        }
        let written = members::checkpoint(ex, &members::Member {
            squadron_id: item, roster_generation: row.roster_generation, ordinal: i32::from(row.ordinal),
            member_incarnation: row.incarnation, shield: row.shield, checkpoint_revision: row.expected_revision,
        }).await.map_err(db_err)?;
        if let Some(written) = written {
            for definition in &entry.slots {
                let index = usize::try_from(definition.slot).map_err(|_| refuse())?;
                let resource = row.slots[index].as_ref().ok_or_else(refuse)?;
                let old = states.iter().find(|state| state.member_incarnation == row.incarnation && state.slot == definition.slot).ok_or_else(refuse)?;
                let fence = fences.iter().find(|fence| fence.slot == definition.slot).ok_or_else(refuse)?;
                let wanted = abilities::MemberAbility { squadron_id: item, roster_generation: generation,
                    member_incarnation: row.incarnation, slot: definition.slot, remaining: resource.remaining,
                    cooldown_start: resource.cooldown.map(|cooldown| cooldown.started_at),
                    cooldown_end: resource.cooldown.map(|cooldown| cooldown.ends_at) };
                abilities::checkpoint_member(ex, old, &wanted, fence).await.map_err(db_err)?.ok_or_else(refuse)?;
            }
            saved.push(crate::space::combat::squadron::SavedMember {
                roster_generation: row.roster_generation, ordinal: row.ordinal, incarnation: row.incarnation,
                expected_revision: row.expected_revision, revision: written.checkpoint_revision, shield: row.shield, slots: row.slots,
            });
        }
    }
    Ok((saved.len() == ordered.len(), saved))
}

pub(crate) async fn checkpoint_squadron_captures(ex: &(impl Executor + ?Sized),
    captures: &[crate::space::combat::squadron::SquadronCapture]) -> Result<Vec<crate::space::combat::squadron::SquadronSave>, CallError> {
    let mut ordered: Vec<_> = captures.iter().collect();
    ordered.sort_by_key(|capture| capture.item_id);
    let ids: Vec<_> = ordered.iter().map(|capture| capture.item_id).collect();
    if !ids.is_empty() { infinity_storage::dao::items::fighters::lock_bindings(ex, &ids, None).await.map_err(db_err)?; }
    let mut saves = Vec::with_capacity(ordered.len());
    for capture in ordered {
        let generation = capture.members.first().map(|row| row.roster_generation).unwrap_or(0);
        let (complete, saved) = checkpoint_squadron_members(ex, capture.item_id, generation, &capture.entry, &capture.members).await?;
        saves.push(crate::space::combat::squadron::SquadronSave {
            item_id: capture.item_id, generation: capture.generation, revision: capture.revision, sampled_at: capture.sampled_at, complete, saved,
        });
    }
    Ok(saves)
}

/// Persist dirty actor health and carried loaded rows in one batch.
/// A single snapshot writes its three dogma rows. A squadron snapshot updates
/// only existing member rows through the member checkpoint, and never inserts
/// a member or changes quantity. A squadron id means every captured survivor saved.
/// A partial member write does not clear that actor.
pub(crate) async fn checkpoint_conditions_in<E: Send>(
    ex: &(impl Executor + ?Sized),
    outbox: &mut crate::db::outbox::Outbox<E>,
    system: i64,
    snapshots: &[ActorConditionSnapshot],
    facts: Option<&crate::space::snapshot::FactCheckpoint>,
 ) -> Result<crate::space::combat::squadron::CommittedCheckpoint, CallError> {
    let writes: Vec<_> = snapshots.iter().flat_map(|snapshot| snapshot.loaded.iter().cloned()).collect();
    let mut roots: Vec<_> = snapshots.iter().map(|snapshot| snapshot.item_id).chain(writes.iter().map(|row| row.ship)).collect();
    if let Some(frame) = facts {
        for capture in frame.captures() {
            if let Some(item) = capture.single().map(|row| row.item_id).or_else(|| capture.squadron().map(|row| row.item_id)) {
                roots.push(item);
            }
        }
    }
    roots.sort_unstable();
    roots.dedup();
    for id in roots {
        infinity_storage::dao::items::ship::lock_reload_ship(ex, id).await.map_err(db_err)?;
    }
    loaded::settle_in(ex, &writes).await?;
    crate::space::combat::cargo::settle(ex, &snapshots.iter().flat_map(|s| s.cargo.iter().cloned()).collect::<Vec<_>>()).await?;
    crate::services::effects::heat::damage::checkpoint(ex, &snapshots.iter().flat_map(|s| s.modules.iter().cloned()).collect::<Vec<_>>()).await?;
    let mut rows = Vec::new();
    let mut members = Vec::new();
    for snapshot in snapshots {
        match &snapshot.health {
            crate::space::combat::Health::Single(condition) if snapshot.revision != snapshot.saved_revision => rows.push((snapshot.item_id, [
                condition.now[0],
                condition.stats.max[1] - condition.now[1],
                condition.stats.max[2] - condition.now[2],
            ], condition.shield_at)),
            crate::space::combat::Health::Squadron(squadron) => members.push((snapshot.item_id, squadron)),
            crate::space::combat::Health::Single(_) => {}
        }
    }
    if let Some(facts) = facts {
        let own: std::collections::HashSet<_> = rows.iter().map(|row| row.0).collect();
        rows.extend(facts.condition_rows().filter(|row| !own.contains(&row.0)));
        facts.append(outbox);
    }
    let mut written = if rows.is_empty() { Vec::new() } else {
        infinity_storage::dao::items::dogma::save_conditions(
            ex, system,
            &[ATTR_SHIELD_CHARGE, ATTR_ARMOR_DAMAGE, ATTR_HULL_DAMAGE],
            &rows,
        ).await.map_err(db_err)?
    };
    let mut captures: Vec<_> = members.iter().filter_map(|(item, squadron)| {
        let rows = squadron.member_writes();
        if rows.is_empty() { return None; }
        let generation = rows[0].roster_generation;
        if rows.iter().any(|row| row.roster_generation != generation) { return None; }
        let snapshot = snapshots.iter().find(|snapshot| snapshot.item_id == *item)?;
        Some(crate::space::combat::squadron::SquadronCapture {
            item_id: *item, generation: snapshot.generation, revision: snapshot.revision, sampled_at: snapshot.sampled_at, members: rows, entry: squadron.checkpoint_authority(),
        })
    }).collect();
    captures.sort_by_key(|capture| capture.item_id);
    if let Some(frame) = facts {
        for capture in frame.captures() {
            if let crate::space::combat::squadron::DirtyConditionCapture::Squadron(squadron) = capture {
                if !captures.iter().any(|row| row.item_id == squadron.item_id) { captures.push(squadron); }
            }
        }
    }
    let saves = checkpoint_squadron_captures(ex, &captures).await?;
    written.sort_unstable();
    written.dedup();
    Ok(crate::space::combat::squadron::CommittedCheckpoint { singles: written, saves })
}

/// Reload a docked ship's durable condition and advance shield recharge while offline.
/// In-space ships must use `load_condition_with_fit` with a fit loaded in space.
pub(crate) async fn load_docked_condition(db: &Db, world: &World, char_id: i64, ship: i64) -> Result<[f64; 3], CallError> {
    let fit = Fit::load(db, world.sde().clone(), char_id, ship).await?;
    load_condition_with_fit(db, ship, &fit.dogma).await
}

/// A restored condition that is not visible until installed.
pub(crate) struct ConditionSeed(Condition);

impl ConditionSeed {
    pub(crate) fn fractions(&self) -> [f64; 3] {
        [0, 1, 2].map(|i| if self.0.stats.max[i] > 0.0 {
            (self.0.now[i] / self.0.stats.max[i]).clamp(0.0, 1.0)
        } else { 0.0 })
    }

    /// Rebase a cold seed before native publication; the caller must mark a changed seed dirty after installation.
    pub(crate) fn rebase_with_fit(&mut self, fit: &infinity_dogma::Evaluator, key: Key) -> Result<([f64; 3], bool), CallError> {
        let stats = ShipStats::from_fit(fit, key);
        if !crate::space::combat::valid_condition(&Condition { stats: stats.clone(), now: [0.0; 3], shield_at: 0 }) {
            return Err(CallError::Internal(anyhow::anyhow!("invalid fitted condition")));
        }
        let changed = crate::space::combat::rebase_condition(&mut self.0, stats);
        Ok((self.fractions(), changed))
    }

    pub(crate) fn scalars(&self) -> (f64, f64, f64) {
        (self.0.now[0], self.0.stats.max[1] - self.0.now[1], self.0.stats.max[2] - self.0.now[2])
    }

    /// Consume a validated cold seed for installation in the owning system actor.
    pub(crate) fn into_condition(self) -> Condition { self.0 }
}

async fn prepare_condition(ex: &(impl Executor + ?Sized), ship: i64, stats: ShipStats) -> Result<ConditionSeed, CallError> {
    let rows = infinity_storage::dao::items::dogma::overrides(ex, ship).await.map_err(db_err)?;
    let at = rows.iter().find(|r| r.attribute_id == ATTR_SHIELD_CHARGE).map(|r| r.updated_at).unwrap_or(0);
    let value = |id| rows.iter().find(|r| r.attribute_id == id).map(|r| r.value);
    let now = filetime_now();
    let values = [value(ATTR_SHIELD_CHARGE), value(ATTR_ARMOR_DAMAGE), value(ATTR_HULL_DAMAGE)];
    if !stats.max.iter().all(|v| v.is_finite() && *v >= 0.0)
        || !stats.resonance.iter().flatten().all(|v| v.is_finite() && *v >= 0.0)
        || !stats.shield_tau_ms.is_finite() || stats.shield_tau_ms < 0.0
        || !values.iter().flatten().all(|v| v.is_finite() && *v >= 0.0) {
        return Err(CallError::Internal(anyhow::anyhow!("invalid ship condition seed")));
    }
    let (levels, health) = restored_condition(&stats, values, at, now);
    if !levels.iter().all(|v| v.is_finite())
        || !health.iter().all(|v| v.is_finite() && *v >= 0.0)
        || levels[0] < 0.0
        || levels.iter().zip(stats.max).any(|(level, max)| *level > max) {
        return Err(CallError::Internal(anyhow::anyhow!("invalid restored ship condition")));
    }
    Ok(ConditionSeed(Condition { stats, now: levels, shield_at: now }))
}

pub(crate) async fn prepare_condition_with_fit(ex: &(impl Executor + ?Sized), ship: i64, fit: &infinity_dogma::Evaluator) -> Result<ConditionSeed, CallError> {
    prepare_condition(ex, ship, ShipStats::from_fit(fit, Key::Ship)).await
}

/// Prepare durable condition using the receiving ship or drone key in a fitted snapshot.
pub(crate) async fn prepare_condition_with_fit_key(
    ex: &(impl Executor + ?Sized),
    item: i64,
    fit: &infinity_dogma::Evaluator,
    key: Key,
) -> Result<ConditionSeed, CallError> {
    prepare_condition(ex, item, ShipStats::from_fit(fit, key)).await
}

pub(super) async fn load_condition_with_fit(db: &Db, ship: i64, fit: &infinity_dogma::Evaluator) -> Result<[f64; 3], CallError> {
    Ok(prepare_condition_with_fit(db, ship, fit).await?.fractions())
}




pub fn forget_ship(ship: i64) {
    state().capacitor.remove(&ship);
}
/// Clear targeting and cached health after a GM removes a spawned ball.
pub(crate) fn forget_gm_spawn(world: &World, id: i64) {
    forget_target(world, id);
}




pub async fn spawn_npc(db: Db, world: Arc<World>, system: i64, id: i64, type_id: i32, owner: Option<i64>) -> Result<(), CallError> {
    let token = world.with(system, move |s| s.capture_ball(id)).await.flatten();
    let brain = prepare_npc_brain(db, &world, Arc::downgrade(&world), system, id, type_id, owner);
    npc::install(&world, system, id, type_id, token, brain).await
}
/// Construct shared live/cold AI and effects without dispatching work or touching an actor.
pub(crate) fn prepare_npc_brain(db: Db, world: &World, weak_world: std::sync::Weak<World>, system: i64, id: i64, type_id: i32, owner: Option<i64>) -> NpcBrain {
    let stats = Arc::new(npc_stats_from_sde(world.sde(), type_id));
    let config = NpcConfig {
        scan_resolution: stats.scan_resolution,
        fly_range: stats.fly_range,
        aggro_range: stats.aggro_range,
        rate_of_fire_ms: stats.rate_of_fire_ms,
        repairs: stats.repairs,
    };
    let mut brain = NpcBrain::new(owner, config, {
        let sde = world.sde().clone();
        let effects: NpcEffects = Arc::new(move |s, action| -> Option<NpcFuture> {
            use super::effects::space_source::{PreparedCombatAttempt, SourceGuard};
            let mut prepare = |source, target, generation, module, effect, weapon| {
                let guard = SourceGuard::Npc { source, target, generation };
                match s.prepare_body_combat_source(source, module, effect, weapon,
                    infinity_service::facts::FactOrigin::Natural, move |s| guard.valid(s)) {
                    Ok(facts) => Some(PreparedCombatAttempt::new(facts, weak_world.clone(), system)),
                    Err(crate::space::combat_facts::Refusal::Full) => { capacity::refusal(system); None }
                    Err(crate::space::combat_facts::Refusal::Invalid | crate::space::combat_facts::Refusal::Replay | crate::space::combat_facts::Refusal::Busy) => None,
                    Err(error) => { warn!(target: "infinity_server::services::combat", "npc {id} source admission: {error:?}"); None }
                }
            };
            let (mut missile_attempt, mut turret_attempt, mut effect_attempt) = (None, None, None);
            match &action {
                NpcAction::Shot { me, victim, generation } => {
                    if let Some((charge, _)) = stats.missile {
                        missile_attempt = Some(prepare(me.id, victim.id, *generation, None, None, Some(charge))?);
                    }
                    if stats.turret_effect.is_some() || stats.damage.iter().any(|damage| *damage > 0.0) {
                        turret_attempt = Some(prepare(me.id, victim.id, *generation, None, None, None)?);
                    }
                }
                NpcAction::Effect { me, victim, effect_id, source_module, generation, .. } => {
                    let effect = super::effects::registry::resolve(&sde, *effect_id)?;
                    let tracked = matches!(effect.kind, super::effects::EffectKind::Turret | super::effects::EffectKind::Missile
                        | super::effects::EffectKind::Smartbomb | super::effects::EffectKind::RemoteRepair { .. }
                        | super::effects::EffectKind::Vorton
                        | super::effects::EffectKind::Projected { jamming: super::effects::JammingType::Scramble });
                    if tracked {
                        let weapon = if matches!(effect.kind, super::effects::EffectKind::Missile) {
                            sde.types.attribute(me.type_id, infinity_core::consts::dogma::ATTR_ENTITY_MISSILE_TYPE)
                                .map(|value| value as i32).filter(|id| *id > 0 && sde.types.get(*id).is_some())
                        } else { None };
                        effect_attempt = Some(prepare(me.id, victim.id, *generation,
                            (*source_module > 0).then_some(*source_module), (*effect_id > 0).then_some(i64::from(*effect_id)), weapon)?);
                    }
                }
                NpcAction::Repair => {}
            }
            if matches!(action, NpcAction::Shot { .. } | NpcAction::Effect { .. }) {
                crate::space::abyssal::vila_action(s, id);
            }
            let db = db.clone();
            let weak_world = weak_world.clone();
            let stats = stats.clone();
            Some(Box::pin(async move {
                let Some(world) = weak_world.upgrade() else { return };
                match action {
                    NpcAction::Shot { me, victim, generation } => {
                        if let Err(e) = npc_shot(&db, &world, system, id, type_id, &stats, me, victim, generation, missile_attempt, turret_attempt).await {
                            if !capacity::is_refusal(&e) {
                                warn!(target: "infinity_server::services::combat", "npc {id}: {}", match e {
                                    CallError::Internal(e) => format!("{e:#}"),
                                    CallError::User { msg, .. } => msg,
                                });
                            }
                        }
                    }
                    NpcAction::Effect { me, victim, effect_id, source_module, duration_ms, generation } => {
                        if let Some(effect) = super::effects::registry::resolve(world.sde(), effect_id) {
                            let result = if matches!(effect.kind, super::effects::EffectKind::Smartbomb) {
                                // A smartbomb samples its own fit and victim
                                // geometry inside the final actor turn, so no
                                // typed packet is captured for it.
                                let Some(attempt) = effect_attempt else { return };
                                super::effects::aoe::apply_npc(&db, &world, system, source_module, &me, &victim,
                                    &effect, duration_ms, generation, attempt).await
                            } else {
                                let source = me.id;
                                let target = victim.id;
                                let effect_for_capture = effect.clone();
                                let Some(inputs) = world.with(system, move |s| {
                                    if !s.npc_projection_valid(source, target, generation) { return None; }
                                    s.with_combat_fit(source, |fit, key, _|
                                        super::effects::parameters::capture_source(fit, key, &effect_for_capture, duration_ms))
                                }).await.flatten() else { return };
                                let inputs = match inputs {
                                    Ok(inputs) => inputs,
                                    Err(error) => {
                                        if !capacity::is_refusal(&error) {
                                            warn!(target: "infinity_server::services::combat", "npc {id} effect {effect_id} capture: {}", match &error {
                                                CallError::Internal(error) => format!("{error:#}"),
                                                CallError::User { msg, .. } => msg.clone(),
                                            });
                                        }
                                        return;
                                    }
                                };
                                let cx = super::effects::space_source::SourceContext {
                                    db: &db, world: &world, system, source: &me, target: &victim,
                                    module: source_module, effect: &effect, duration_ms, inputs: &inputs,
                                    guard: super::effects::space_source::SourceGuard::Npc { source, target, generation },
                                    attacker: None, drone: None, phase: crate::space::drone::DronePhase::Begin,
                                };
                                super::effects::space_source::apply(&cx, effect_attempt).await
                            };
                            match &result {
                                Err(CallError::Internal(error)) => warn!(target: "infinity_server::services::combat", "npc {id} effect {effect_id}: {error:#}"),
                                Err(error) if capacity::is_refusal(error) => {}
                                Err(CallError::User { msg, .. }) if !matches!(effect.kind, super::effects::EffectKind::Projected { .. }) =>
                                    warn!(target: "infinity_server::services::combat", "npc {id} effect {effect_id}: {msg}"),
                                _ => {}
                            }
                        }
                    }
                    NpcAction::Repair => npc_repair(&world, system, id, &stats),
                }
            }))
        });
        effects
    });
    brain.max_target_range = world.sde().types.attribute(type_id, ATTR_MAX_TARGET_RANGE)
        .or_else(|| world.sde().dogma.attribute(ATTR_MAX_TARGET_RANGE).and_then(|a| a.default_value).filter(|value| *value > 0.0));
    for entry in world.sde().types.effects(type_id) {
        let Some(effect) = super::effects::registry::resolve(world.sde(), entry.effect_id) else { continue };
        if !matches!(effect.kind, super::effects::EffectKind::Projected { .. } | super::effects::EffectKind::Neutralizer | super::effects::EffectKind::Nosferatu | super::effects::EffectKind::CapTransfer | super::effects::EffectKind::RemoteRepair { .. } | super::effects::EffectKind::Ecm | super::effects::EffectKind::Smartbomb | super::effects::EffectKind::Vorton) { continue; }
        if matches!(effect.kind, super::effects::EffectKind::RemoteRepair { .. }) && !super::effects::npc_repair::supported_for_type(world.sde(), type_id, &effect) {
            let name = world.sde().dogma.effect(entry.effect_id).and_then(|row| row.name.as_deref()).unwrap_or("unknown");
            let _ = super::effects::unsupported::refusal(Some(entry.effect_id), name, type_id);
            continue;
        }
        let duration = if matches!(effect.kind, super::effects::EffectKind::Ecm) {
            let Some(duration) = super::effects::ecm::npc_cycle_duration(world.sde(), type_id, &effect) else { continue };
            duration
        } else {
            match effect.attribute(super::effects::registry::EffectAttribute::Duration) {
                Some(id) => match world.sde().types.attribute(type_id, id) {
                    Some(duration) => duration,
                    None => continue,
                },
                None => -1.0,
            }
        };
        brain.add_effect(entry.effect_id, duration);
    }
    brain
}


#[cfg(all(test, any(feature = "tests-combat", feature = "tests-effects", feature = "tests-slash")))] pub(crate) mod tests;

