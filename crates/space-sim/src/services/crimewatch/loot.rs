//! Loot rights: the sharing predicate, the slim `lootRights` tuple and the
//! `beyonce.CmdAbandonLoot` handler (`michelle.py:GetLootRights`/
//! `HaveLootRight`, `menucheckers/celestialCheckers.py:OfferAbandonCargo`/
//! `OfferAbandonWreck`, `menuFunctions.py:AbandonLoot`/`AbandonAllLoot`,
//! `crimewatch.const:containerGroupsWithLootRights`).
//! A loot root is a positioned wreck or cargo container; its rights tuple is
//! the frozen owner/corporation/fleet team the producer captured. Abandonment
//! is irreversible, changes only the flag and revision, never item owner or
//! contents, and carries no theft consequence.

use super::{control::SafetyLevel, safety::{Assessment, Consequence}, state}; use infinity_service::call::CallError;
use infinity_core::time::filetime_now;
use infinity_storage::dao::items::loot_rights::{self as dao, LootRights};
use crate::db::{outbox::Outbox, Db};
use infinity_sde::Sde;
use infinity_service::call::{db_err, notify_error}; use infinity_service::identity::Identity;
use crate::space::World;
use infinity_core::{consts::{GROUP_CARGO_CONTAINER, GROUP_WRECK, LOOT_RIGHTS_GROUPS, WORMHOLE_SYSTEM_END, WORMHOLE_SYSTEM_START}, messages};
use marshal::Value;
use std::sync::Arc;
use crate::space::system::npc_wrecks::NpcWreckAbandon;

/// Client `inventorycommon/const.py:maxSystemItem`; `idCheckers.IsNPC`'s
/// lower bound and `IsSystem`'s upper bound.
const MAX_SYSTEM_ITEM: i64 = 9_999;
/// Client `inventorycommon/const.py:minPlayerOwner`; `idCheckers.IsNPC`'s
/// upper bound.
const MIN_PLAYER_OWNER: i64 = 90_000_000;
/// Client `eveuniverse/security.py:SecurityClassFromLevel`: `securityClassSafeSec`
/// starts at 0.95; `CanAttackFreely`'s corporation and war branches apply only
/// outside that class.
const SAFE_SEC_MINIMUM: f64 = 0.95;
/// Client `inventorycommon/const.py:typePlanetaryLaunchContainer`; customs
/// containers can never be abandoned (`IsPlanetaryLaunchContainer`).
pub(crate) const TYPE_PLANETARY_LAUNCH_CONTAINER: i32 = 2_263;
/// `corporation` is the caller's corporation only when it is a player
/// corporation: an NPC-corporation member never shares, so it carries 0.
#[derive(Clone, Copy)]
pub(crate) struct LootCaller {
    pub character: i64,
    pub corporation: i64,
    pub fleet: Option<i64>,
}

/// Build the caller snapshot from the identity, the SDE NPC-corporation
/// set and the live fleet roster.
pub(crate) fn caller(sde: &Sde, identity: &Identity) -> LootCaller {
    LootCaller {
        character: identity.char_id,
        corporation: (identity.corp_id != 0 && sde.npc_corporations.get(identity.corp_id).is_none())
            .then_some(identity.corp_id).unwrap_or(0),
        fleet: crate::services::fleets::loot_fleet(identity.char_id),
    }
}

/// `idCheckers.IsNPC`: an NPC owner's loot is free for everyone.
fn is_npc_owner(id: i64) -> bool {
    (MAX_SYSTEM_ITEM + 1..MIN_PLAYER_OWNER).contains(&id)
}

/// `idCheckers.IsSystem`: an EVE-system owner's loot is free for everyone.
fn is_system_owner(id: i64) -> bool {
    id <= MAX_SYSTEM_ITEM
}

/// `michelle.py:HaveLootRight` exactly: self or NPC item owner, abandoned,
/// registered owner, matching non-NPC corporation, matching registered
/// current fleet, or a freely attackable owner. Without the tuple the
/// client's own fallback is a player-corporation match on the item owner.
pub(crate) fn has_rights(caller: &LootCaller, item_owner: i64, rights: Option<&LootRights>, freely_attackable: bool) -> bool {
    if caller.character == item_owner || is_npc_owner(item_owner) { return true; }
    match rights {
        Some(rights) => {
            if rights.abandoned || caller.character == rights.owner { return true; }
            if caller.corporation != 0 && (caller.corporation == rights.owner || Some(caller.corporation) == rights.corporation) { return true; }
            if caller.fleet.is_some() && caller.fleet == rights.fleet { return true; }
            freely_attackable
        }
        None => caller.corporation != 0 && caller.corporation == item_owner,
    }
}

/// `crimewatchSvc.CanAttackFreely` for a loot root owner: the caller
/// corporation's friendly-fire legality, read from its resident law only,
/// and whether a live war pair crosses the two verified organizations.
/// `None` on the friendly-fire fact means the caller's law could not be
/// read; the verdict refuses as unavailable rather than fabricating a
/// `false` that punishes a legal take.
#[derive(Clone, Copy, Default)]
pub(crate) struct LootOrgs {
    /// The root's own corporation: the slim `corpID` the client reads on
    /// the root item, never the owner's current membership.
    pub owner_corporation: i64,
    /// The caller corporation's real friendly-fire legality from its
    /// resident law, always verified by the caller's `loot_orgs`, never
    /// a degraded `false`.
    pub friendly_fire_legal: bool,
    /// A live war crosses {caller corporation, caller alliance} × {root
    /// corporation, root alliance} in either direction.
    pub at_war: bool,
}

/// Whether one war declaration crosses side `a`'s {corporation, alliance}
/// pair against side `b`'s, in either direction; scalar comparison, no
/// per-call set allocation.
pub(crate) fn war_crosses(declared_by: i64, against: i64,
    a_corporation: i64, a_alliance: Option<i64>, b_corporation: i64, b_alliance: Option<i64>) -> bool {
    let in_a = |id: i64| id > 0 && (id == a_corporation || Some(id) == a_alliance);
    let in_b = |id: i64| id > 0 && (id == b_corporation || Some(id) == b_alliance);
    (in_a(declared_by) && in_b(against)) || (in_b(declared_by) && in_a(against))
}

/// `crimewatchSvc.CanAttackFreely` for a loot root owner: system or self,
/// zero-security space, the owner's criminal or suspect flag, an engagement
/// with the taker, a confirmed outlaw security value, and outside safe-sec
/// (security 0.95+) for a player-corporation caller, a live mutual war or a
/// friendly-fire-legal corporation match on the root or its owner's
/// corporation. `owner_security` is the owner's confirmed scalar: the durable
/// read on the service path, the resident scalar inside an actor.
pub(crate) fn freely_attackable(owner: i64, caller: &LootCaller, orgs: &LootOrgs, system_security: f64, owner_security: Option<f64>, now: i64) -> bool {
    if caller.character == owner || is_system_owner(owner) || system_security <= 0.0 { return true; }
    let st = state();
    if st.engagements.get(&(owner, caller.character)).is_some_and(|until| *until > now)
        || st.engagements.get(&(caller.character, owner)).is_some_and(|until| *until > now) { return true; }
    if st.pilots.get(&owner).is_some_and(|pilot| pilot.criminal_until > now || pilot.suspect_until > now) { return true; }
    if owner_security.is_some_and(|value| value <= infinity_config::game().crimewatch.outlaw_threshold) { return true; }
    if caller.corporation == 0 || system_security >= SAFE_SEC_MINIMUM { return false; }
    if orgs.at_war { return true; }
    orgs.friendly_fire_legal && (owner == caller.corporation || orgs.owner_corporation == caller.corporation)
}

/// The owner's resident confirmed security scalar, when one hull still
/// holds it; a contended gate reports none rather than waiting.
pub(crate) fn resident_security(character: i64) -> Option<f64> {
    let gate = state().pilots.get(&character)?.publication_gate.get()?.clone();
    let publication = gate.try_lock().ok()?;
    publication.security.upgrade()?.confirmed()
}

/// Whether a group is in `crimewatch.const:containerGroupsWithLootRights`
/// (wreck, cargo container, freight container, spew container).
pub(crate) fn is_loot_rights_group(group: i32) -> bool {
    LOOT_RIGHTS_GROUPS.contains(&group)
}

/// The groups the client's abandon menus offer: `OfferAbandonWreck` requires
/// `IsWreck` (groupWreck) and `OfferAbandonCargo` requires `IsCargoContainer`
/// (groupCargoContainer); freight and spew containers get no abandon offer.
pub(crate) fn is_loot_root_group(group: i32) -> bool {
    group == GROUP_WRECK || group == GROUP_CARGO_CONTAINER
}

/// Whether the system ID range is wormhole space, the same client range
/// `IsWormholeSystem` answers.
pub(crate) fn is_wormhole_system(system: i64) -> bool {
    (WORMHOLE_SYSTEM_START..=WORMHOLE_SYSTEM_END).contains(&system)
}

/// `client_pickup_requires_partial` is `crimewatchSvc.CheckCanTakeItems`'s
/// gate: a non-wormhole system on a `containerGroupsWithLootRights` group.
/// `rights` is the already-evaluated `has_rights` result. An unauthorized
/// removal requires Partial where the client blocks it; its suspect flag
/// only exists in empire space.
pub(crate) fn assessment(empire: bool, wormhole: bool, rights: bool, client_pickup_requires_partial: bool) -> Assessment {
    if rights { return Assessment { required: SafetyLevel::Full, consequence: Consequence::None }; }
    Assessment {
        required: if client_pickup_requires_partial { SafetyLevel::Partial } else { SafetyLevel::Full },
        consequence: if empire && !wormhole { Consequence::Suspect } else { Consequence::None },
    }
}

/// The suspect deadline one committed unauthorized take owes its taker:
/// the shared suspect-duration policy, absolute FILETIME.
pub(crate) fn suspect_deadline(now: i64) -> i64 {
    super::timers::natural_deadline(super::control::TimerKind::Suspect, now)
}

/// The `lootRights` slim tuple the client unpacks as
/// `(ownerID, corpID, fleetID, abandoned)`; absent IDs are `None`.
pub(crate) fn rights_value(rights: &LootRights) -> Value {
    Value::tuple([
        Value::Int(rights.owner),
        rights.corporation.map(Value::Int).unwrap_or(Value::None),
        rights.fleet.map(Value::Int).unwrap_or(Value::None),
        Value::Bool(rights.abandoned),
    ])
}

fn denied() -> CallError { notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION) }
fn busy() -> CallError { notify_error(messages::fitting::CHARGES_SETTLING) }

/// `beyonce.CmdAbandonLoot([itemIDs])`: each named root is a transient or
/// persistent loot root in the caller's current scene. A root the caller
/// has rights over becomes abandoned; an already-abandoned root is an
/// idempotent no-op, and a stale, planetary or unauthorized root refuses.
/// A mixed list completes its permitted entries one at a time; there is no
/// cross-persistence atomicity.
pub(crate) async fn abandon(
    identity: &Identity, db: &Db, world: &Arc<World>, sde: &Arc<Sde>, ids: Vec<i64>,
) -> Result<(), CallError> {
    let Some(system) = identity.system_id else { return Err(denied()) };
    for id in ids {
        match world.with(system, { let identity = *identity; move |s| s.abandon_npc_wreck(&identity, id) }).await {
            Some(NpcWreckAbandon::Done) | Some(NpcWreckAbandon::Already) => continue,
            Some(NpcWreckAbandon::Denied) => return Err(denied()),
            Some(NpcWreckAbandon::Busy) => return Err(busy()),
            Some(NpcWreckAbandon::Absent) | None => abandon_persistent(db, world, sde, identity, system, id).await?,
        }
    }
    Ok(())
}

/// One persistent root's abandon transaction: the root row is locked and
/// re-read inside the transaction, its system location must match the
/// caller's current scene, the group and planetary exclusions rechecked,
/// and the same rights predicate evaluated before the guarded revision
/// update publishes the new slim. A legacy root without metadata inserts
/// only the real abandoned fact under its item owner.
async fn abandon_persistent(
    db: &Db, world: &Arc<World>, sde: &Arc<Sde>, identity: &Identity, system: i64, id: i64,
) -> Result<(), CallError> {
    // The caller's scene presence and the root's identity are actor facts,
    // not an ID guess: the system is loaded on demand, then one actor turn
    // proves visibility, captures the root's ball incarnation and reads the
    // resident-law scalar under the read side of the same law fence a rare
    // organization write must take to install new law; a docked caller, a
    // remote system and a non-root ball all fail before any row is locked.
    if world.system(system).await.is_err() { return Err(denied()) }
    let caller = caller(sde, identity);
    // The deterministic rights branches admit first on the same row the
    // locked transaction re-reads: an already-authorized caller never pays
    // the resident-law visit and is never blocked by an unrelated friendly-
    // fire failure.
    let Some(fresh) = dao::root(db, id).await.map_err(db_err)? else { return Err(denied()) };
    if fresh.location_id != system { return Err(denied()) }
    let group = sde.types.get(fresh.type_id).and_then(|ty| ty.group_id).unwrap_or(0);
    if !is_loot_root_group(group) || fresh.type_id == TYPE_PLANETARY_LAUNCH_CONTAINER { return Err(denied()) }
    let needs_orgs = !has_rights(&caller, fresh.owner_id, fresh.rights.as_ref().map(|stored| &stored.rights), false);
    let _law = super::law::LawCold::acquire(world).await;
    // The same authority a resident actor evaluates: visibility, the root
    // ball's exact incarnation token, and, only when the deterministic
    // branches deny, the ball's slim organizations plus the caller's
    // resident law, all in this single actor turn; the committed publish
    // re-verifies the token, so a departed or replaced ball never carries
    // a value committed against the old scene.
    let (present, token, orgs) = {
        let now = filetime_now();
        world.with(system, { let char_id = identity.char_id; move |s| (
            s.visible_to(char_id, id),
            s.capture_ball(id),
            if needs_orgs { Some(s.loot_orgs(char_id, id, now)) } else { None },
        )}).await.unwrap_or((false, None, None))
    };
    if !present { return Err(denied()) }
    let Some(token) = token else { return Err(denied()) };
    let orgs = orgs.transpose()?;
    let sde_tx = sde.clone();
    let world_tx = world.clone();
    db.transaction(
        move |tx, _: &mut Outbox<()>| {
            let sde = sde_tx.clone();
            Box::pin(async move {
                let Some(root) = dao::root(tx, id).await.map_err(db_err)? else { return Err(denied()) };
                // The named root must be in the caller's own scene: a remote
                // system or another scene's root can never be abandoned here.
                if root.location_id != system { return Err(denied()) }
                let group = sde.types.get(root.type_id).and_then(|ty| ty.group_id).unwrap_or(0);
                if !is_loot_root_group(group) || root.type_id == TYPE_PLANETARY_LAUNCH_CONTAINER { return Err(denied()) }
                let allowed = if has_rights(&caller, root.owner_id, root.rights.as_ref().map(|stored| &stored.rights), false) {
                    true
                } else {
                    // The locked verdict needs the resolved authority; a
                    // rights row that changed since the fast-path read is
                    // busy, never a fabricated refusal.
                    let Some(orgs) = orgs else { return Err(busy()) };
                    let now = filetime_now();
                    let system_security = sde.map.system(system).and_then(|row| row.security).unwrap_or(0.0);
                    let freely = freely_attackable(root.owner_id, &caller, &orgs, system_security, resident_security(root.owner_id), now);
                    has_rights(&caller, root.owner_id, root.rights.as_ref().map(|stored| &stored.rights), freely)
                };
                if !allowed { return Err(denied()) }
                if root.rights.as_ref().is_some_and(|stored| stored.rights.abandoned) { return Ok(None) }
                let expected = root.rights.as_ref().map(|stored| stored.revision).unwrap_or(0);
                match dao::abandon(tx, id, expected).await.map_err(db_err)? {
                    Some(stored) => Ok(Some(rights_value(&stored.rights))),
                    None => match dao::get(tx, id).await.map_err(db_err)? {
                        Some(stored) if stored.rights.abandoned => Ok(None),
                        Some(_) => Err(busy()),
                        None => {
                            // Legacy root: only the real abandoned fact is new;
                            // the factual item owner carries the row.
                            let rights = LootRights { owner: root.owner_id, corporation: None, fleet: None, abandoned: true };
                            dao::insert(tx, id, &rights).await.map_err(db_err)?;
                            Ok(Some(rights_value(&rights)))
                        }
                    },
                }
            })
        },
        move |value, _| async move {
            if let Some(value) = &value {
                world_tx.post(system, { let value = value.clone(); move |s| {
                    if s.ball_token_current(token) { s.publish_slim_field(id, "lootRights", Some(value)); }
                }});
            }
            Ok::<Option<Value>, CallError>(value)
        },
    ).await?;
    Ok(())
}

#[cfg(all(test, feature = "tests-combat"))]
mod tests;
