//! Loot rights: the sharing predicate, the slim `lootRights` tuple and the
//! `beyonce.CmdAbandonLoot` handler (`michelle.py:GetLootRights`/
//! `HaveLootRight`, `menucheckers/celestialCheckers.py:OfferAbandonCargo`/
//! `OfferAbandonWreck`, `menuFunctions.py:AbandonLoot`/`AbandonAllLoot`,
//! `crimewatch.const:containerGroupsWithLootRights`).
//! A loot root is a positioned wreck or cargo container; its rights tuple is
//! the frozen owner/corporation/fleet team the producer captured. Abandonment
//! is irreversible, changes only the flag and revision, never item owner or
//! contents, and carries no theft consequence.
//! A deduplicated mixed batch reserves the pilot/session and all scene roots
//! before one sorted-lock durable transaction; transient flags and every slim
//! publish only after COMMIT. Any refused target leaves the whole batch intact.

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

/// `beyonce.CmdAbandonLoot([itemIDs])`: reserve the complete scene authority,
/// validate every durable root under sorted locks, then commit before changing
/// any transient rights or publishing any slim. Duplicate IDs are idempotent.
pub(crate) async fn abandon(
    identity: &Identity, expected_session: i64, db: &Db, world: &Arc<World>, sde: &Arc<Sde>, mut ids: Vec<i64>,
) -> Result<(), CallError> {
    ids.sort_unstable();
    ids.dedup();
    if ids.is_empty() { return Err(denied()); }
    // The admitted worker owns the reservations through COMMIT and publication,
    // even if the requesting connection disappears.
    let (identity, db, world, sde) = (*identity, db.clone(), world.clone(), sde.clone());
    super::law::owned(abandon_batch(identity, expected_session, db, world, sde, ids)).await
}

async fn abandon_batch(
    identity: Identity, expected_session: i64, db: Db, world: Arc<World>, sde: Arc<Sde>, ids: Vec<i64>,
) -> Result<(), CallError> {
    let (Some(system), Some(ship)) = (identity.system_id, identity.ship_id) else { return Err(denied()); };
    if identity.station_id.is_some() { return Err(denied()); }
    let _ship = world.lock_ship(ship).await;
    let _law = super::law::LawCold::acquire(&world).await;
    let batch = world.with(system, move |s| s.reserve_loot_abandon(identity, expected_session, &ids))
        .await.ok_or_else(denied)??;
    let persistent: Vec<_> = batch.roots.iter().filter(|root| !root.transient).map(|root| root.id).collect();
    let caller = caller(&sde, &identity);
    let batch = Arc::new(batch);
    let admission = batch.clone();
    if !world.with(system, move |s| admission.current(s)).await.unwrap_or(false) { return Err(busy()); }
    let tx_batch = batch.clone();
    let publish_world = world.clone();
    db.transaction(
        move |tx, _: &mut Outbox<()>| {
            let (sde, batch, persistent) = (sde.clone(), tx_batch.clone(), persistent.clone());
            Box::pin(async move {
                if !infinity_storage::dao::characters::ship::lock_location(tx, identity.char_id, None, ship, None, system)
                    .await.map_err(db_err)? { return Err(denied()); }
                let roots = dao::roots_for_update(tx, &persistent).await.map_err(db_err)?;
                if roots.len() != persistent.len() { return Err(denied()); }
                if !infinity_storage::dao::items::reservations::reserved(tx, &persistent).await.map_err(db_err)?.is_empty()
                    || infinity_storage::dao::items::corporation_locks::reserved(tx, &persistent, None).await.map_err(db_err)? {
                    return Err(busy());
                }
                let lifecycle = infinity_storage::dao::items::persistent_debris::by_roots(tx, &persistent).await.map_err(db_err)?;
                let now = filetime_now();
                let security = sde.map.system(system).and_then(|row| row.security).unwrap_or(0.0);
                // Validate the entire set before its first write.
                for root in &roots {
                    let captured = &batch.roots[batch.roots.binary_search_by_key(&root.item_id, |root| root.id).map_err(|_| denied())?];
                    if root.location_id != system || root.type_id != captured.type_id || root.owner_id != captured.owner
                        || lifecycle.get(&root.item_id).is_some_and(|meta| meta.expires_at <= now) { return Err(denied()); }
                    let rights = root.rights.as_ref().map(|stored| &stored.rights);
                    if !has_rights(&caller, root.owner_id, rights, false) {
                        let orgs = captured.orgs.as_ref().ok_or_else(busy)?;
                        let freely = freely_attackable(root.owner_id, &caller, orgs, security, resident_security(root.owner_id), now);
                        if !has_rights(&caller, root.owner_id, rights, freely) { return Err(denied()); }
                    }
                }
                let mut changed = Vec::new();
                for root in roots {
                    if root.rights.as_ref().is_some_and(|stored| stored.rights.abandoned) { continue; }
                    let rights = match root.rights {
                        Some(stored) => dao::abandon(tx, root.item_id, stored.revision).await.map_err(db_err)?
                            .ok_or_else(busy)?.rights,
                        None => {
                            let rights = LootRights { owner: root.owner_id, corporation: None, fleet: None, abandoned: true };
                            dao::insert(tx, root.item_id, &rights).await.map_err(db_err)?;
                            rights
                        }
                    };
                    changed.push((root.item_id, rights));
                }
                Ok(changed)
            })
        },
        move |changed, _| async move {
            publish_world.with(system, move |s| batch.publish(s, changed)).await
                .ok_or_else(|| CallError::Internal(anyhow::anyhow!("loot abandonment actor stopped")))?;
            Ok::<(), CallError>(())
        },
    ).await
}

#[cfg(all(test, feature = "tests-combat"))]
mod tests;
