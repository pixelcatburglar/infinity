//! Item movement and authorization for invInventory (eve/client/script/environment/invCache.py).
//! Sources and destinations use fresh ancestry, owner-bound bay permissions and
//! sampled physical reachability from game.items and the system actor. Shared-bay
//! deposits preserve item ownership; whole takes acquire the subtree after pending
//! reload settlement. Enacted corporation blueprint locks and pending vote-case
//! reservations freeze originals inside a moving subtree. A hidden
//! internal-modifier item is never a selected move root or destination flag and
//! travels only inside its hull. A removal from a foreign loot-rights root
//! re-checks the frozen sharing tuple and the caller's resident law under
//! the same row locks as the move; an unauthorized removal commits with a
//! suspect consequence. POS tower control is not modelled.
//! Resident hulls from the source, destination and reservation ancestry share
//! ship locks acquired after the economy lock and before loaded-hold gates.

use super::access::{Container}; use infinity_service::inventory::corporate_custody;
use super::destination::{Custody, Destination};
use super::is_internal_modifier_flag;
use infinity_service::inventory::is_fitting_flag;
use infinity_service::items::notify_corp_item_change; use infinity_service::items::notify_item_change;
use super::reachability::{Endpoint, Reachability};
use super::stacks::split_stack;
use infinity_core::consts::{CATEGORY_SHIP, FLAG_CARGO, FLAG_CORP_DELIVERIES, FLAG_HANGAR, IX_FLAG, IX_LOCATION_ID, IX_OWNER_ID, IX_SINGLETON, IX_STACK_SIZE, LOCATION_JUNKYARD};
use infinity_storage::dao::items::{inventory as inventory_dao, loading::{Item, ItemQuery}};
use {infinity_storage::Executor, crate::db::outbox::Outbox};
use infinity_core::messages;
use infinity_sde::Sde;
use infinity_service::call::{db_err, notify_error, CallError}; use infinity_service::items::load_items;
use marshal::Value;
use tracing::warn;
use infinity_service::identity::Identity;
use crate::db::{Db, outbox::Notification};
use crate::space::{NotifyTx, World};
use std::sync::Arc;
use crate::services::crimewatch::{loot, safety::Consequence};

pub(super) const FLAG_AUTOFIT: i32 = 0;

/// The ordinary `Container::Item` default flag and the corporation-deliveries
/// refusal shared by persistent movement and transient loot moves. Not used by
/// the office/SAG-specific branches: they keep their own flag rules.
pub(crate) fn item_destination_flag(destination_category: i64, requested: Option<i32>) -> Option<i32> {
    match requested {
        Some(flag) if flag == FLAG_CORP_DELIVERIES => None,
        Some(flag) => Some(flag),
        None => Some(if destination_category == i64::from(CATEGORY_SHIP) { FLAG_CARGO } else { FLAG_HANGAR }),
    }
}

/// Classify a defaulted move flag for one source type: returns the flag a
/// plain move stores plus whether a real fitting slot is required. A `true`
/// result with flag `FLAG_AUTOFIT` is only the autofit request still owed a
/// `free_slot` pick, never an already chosen slot.
pub(crate) fn classify_move_flag(source_category: i64, defaulted_flag: i32) -> (i32, bool) {
    if defaulted_flag == FLAG_AUTOFIT
        && (source_category == i64::from(infinity_core::consts::CATEGORY_MODULE)
            || source_category == i64::from(infinity_core::consts::CATEGORY_SUBSYSTEM)) {
        return (FLAG_AUTOFIT, true);
    }
    if is_fitting_flag(defaulted_flag) { return (defaulted_flag, true); }
    (if defaulted_flag == FLAG_AUTOFIT { FLAG_CARGO } else { defaulted_flag }, false)
}

pub(in crate::services) enum MoveEffect {
    Bank(super::super::combat::banks::BankStop),
    Online(super::super::effects::online::OnlineChanged),
    DebrisEmpty { system: i64, root: i64, empty: bool },
}
crate::progress::leaf_effect!(MoveEffect);

impl From<super::super::effects::online::OnlineChanged> for MoveEffect {
    fn from(change: super::super::effects::online::OnlineChanged) -> Self { Self::Online(change) }
}

pub(in crate::services) fn dispatch_move<T>(value: T, outbox: Outbox<MoveEffect>, world: &World, mut notify: impl FnMut(Notification) -> Result<(), CallError>) -> Result<T, CallError> {
    super::super::effects::online::dispatch_mixed_entries(value, outbox, world,
        |effect| match effect { MoveEffect::Online(change) => Ok(change), other => Err(other) },
        |effect| { match effect {
            MoveEffect::Bank(stop) => super::super::combat::banks::apply_stop(stop),
            MoveEffect::DebrisEmpty { system, root, empty } => world.post(system, move |s| {
                if s.contains(root) { s.publish_is_empty(root, empty); }
            }),
            MoveEffect::Online(_) => unreachable!(),
        }; Ok(()) },
        |notification| {
            if let Err(error) = notify(notification) { tracing::warn!(target: "infinity_server::services::inventory::movement", "postcommit notification failed: {error:?}"); }
            Ok(())
        })
}

pub(in crate::services) mod authority;
pub(super) mod batch;
use authority::{authorized_destination, authorized_source, authorize_move, loss_root, shared_bay, SourceProof};
/// Move `item_id` (all of it, or `qty` split off a stack) into `container` under `flag`.
/// Returns the ID of the item now at the destination.
pub(crate) async fn move_item(
    identity: &Identity, db: &Db, world: &Arc<World>, sde: &Arc<Sde>, space_system: Option<i64>, sender: NotifyTx,
    container: &Container, item_id: i64, source: Option<i64>, flag: Option<i32>, qty: Option<i64>,
) -> Result<Option<i64>, CallError> {
    let char_id = identity.char_id;
    // Transient endpoints are decided before any `game.items` read: an
    // admitted NPC loot source takes the existing transaction, an admitted
    // transient destination admits only another plain-loot source of the same
    // actor, and everything else keeps the persistent path.
    if let Some(system) = space_system {
        let actor_identity = super::npc_loot::actor_identity(identity, Some(system));
        let (destination_lookup, source_lookup) = {
            let destination_id = match container { Container::Item(id) => Some(*id), _ => None };
            world.with(system, move |s| (
                destination_id.map(|id| s.npc_wreck_view(&actor_identity, id)),
                s.npc_loot_source(&actor_identity, item_id, source),
            )).await.unwrap_or((None, crate::space::system::npc_wrecks::NpcWreckLookup::Absent))
        };
        match source_lookup {
            crate::space::system::npc_wrecks::NpcWreckLookup::Ready(npc) => {
                return match destination_lookup {
                    Some(crate::space::system::npc_wrecks::NpcWreckLookup::Ready(destination)) =>
                        super::npc_loot::transient_move(world, &actor_identity, system, npc, destination, flag, qty).await,
                    Some(crate::space::system::npc_wrecks::NpcWreckLookup::Busy(claim)) => {
                        super::npc_loot::reconcile_busy(world, sde, claim).await;
                        Err(super::npc_loot::busy())
                    }
                    _ => {
                        let (identity, db, world, sde, container) = (*identity, db.clone(), world.clone(), sde.clone(), container.clone());
                        let (done_tx, done_rx) = tokio::sync::oneshot::channel();
                        tokio::spawn(async move {
                            let result = super::npc_loot::take(&identity, &db, &world, &sde, space_system, &container, npc, source, flag, qty, sender).await;
                            let _ = done_tx.send(result);
                        });
                        done_rx.await.map_err(|_| notify_error(messages::fitting::CHARGES_SETTLING))?
                    },
                };
            }
            crate::space::system::npc_wrecks::NpcWreckLookup::Refused(error) => return Err(error),
            crate::space::system::npc_wrecks::NpcWreckLookup::Denied => return Err(super::npc_loot::denied()),
            crate::space::system::npc_wrecks::NpcWreckLookup::Busy(claim) => {
                super::npc_loot::reconcile_busy(world, sde, claim).await;
                return Err(super::npc_loot::busy());
            }
            crate::space::system::npc_wrecks::NpcWreckLookup::Absent => match destination_lookup {
                // Persistent player property is never deposited into a
                // transient root, no matter which caller asked.
                Some(crate::space::system::npc_wrecks::NpcWreckLookup::Ready(_)) => return Err(super::npc_loot::denied()),
                Some(crate::space::system::npc_wrecks::NpcWreckLookup::Refused(error)) => return Err(error),
                Some(crate::space::system::npc_wrecks::NpcWreckLookup::Denied) => return Err(super::npc_loot::denied()),
                Some(crate::space::system::npc_wrecks::NpcWreckLookup::Busy(claim)) => {
                    super::npc_loot::reconcile_busy(world, sde, claim).await;
                    return Err(super::npc_loot::busy());
                }
                _ => {}
            },
        }
    }
    let Some(item) = load_items(db, sde, ItemQuery::Id(item_id)).await.map_err(db_err)?.into_iter().next() else { return Ok(None) };
    let station = identity.station_id;
    let system = space_system;
    let corporation = (identity.corp_id != 0).then_some(identity.corp_id);
    let source_endpoint = Endpoint { location: item.location_id, flag: item.flag_id };
    let source_ancestry = infinity_storage::dao::items::deliveries::ancestry(db, item.location_id).await.map_err(db_err)?;
    let source_bay = shared_bay(sde, source_endpoint, source_ancestry.len(), |id| source_ancestry.iter().find(|row| row.item_id == id));
    let source_shared = source_bay.is_some();
    if source.is_some_and(|id| id != item.location_id) {
        return Err(notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION));
    }
    let destination = authorized_destination(db, sde, container, flag, char_id, station, corporation).await?;
    let Some((location, owner, destination_flag, corporate_destination)) = destination else {
        let destination = match container { Container::Hangar { station_id, .. } | Container::Deliveries { station_id, .. } => *station_id, Container::Item(id) => *id };
        warn!(target: "infinity_server::services::inventory::movement", char_id, item_id, destination, "inventory move authorization refused");
        return Err(notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION));
    };
    let destination_ancestry = infinity_storage::dao::items::deliveries::ancestry(db, location).await.map_err(db_err)?;
    let source_ids: Vec<_> = source_ancestry.iter().map(|row| row.item_id).collect();
    let destination_ids: Vec<_> = destination_ancestry.iter().map(|row| row.item_id).collect();
    let source_root = loss_root(db, &source_ids).await?;
    let destination_root = loss_root(db, &destination_ids).await?;
    let same_root = source_root.is_some() && source_root == destination_root;
    let removal_root = if same_root { None } else { source_root };
    let loot_parent = removal_root.unwrap_or(item.location_id);
    let loot_caller = loot::caller(sde, identity);
    // The deterministic rights branches admit first on a fast-path read;
    // only when none grants does this one-off admission resolve the
    // root-ball/slim + caller-resident-law authority; the owned task
    // re-reads that scalar under the law fence for the locked verdict,
    // and an actor that is gone reports the same stale-source denial.
    let loot_orgs = match system {
        Some(system) if !same_root => match load_items(db, sde, ItemQuery::Id(loot_parent)).await.map_err(db_err)?.into_iter().next() {
            Some(parent) if loot::is_loot_rights_group(i32::try_from(parent.group_id).unwrap_or(0)) => {
                let stored = infinity_storage::dao::items::loot_rights::get(db, loot_parent).await.map_err(db_err)?;
                if loot::has_rights(&loot_caller, parent.owner_id, stored.as_ref().map(|stored| &stored.rights), false) { None } else {
                    Some(world.with(system, move |s| s.loot_orgs(char_id, loot_parent, infinity_core::time::filetime_now())).await
                        .ok_or_else(|| notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION))??)
                }
            }
            _ => None,
        },
        _ => None,
    };
    let caller = (!same_root).then_some(&loot_caller);
    let source_proof = authorized_source(db, sde, &item, source, char_id, station, system, source_shared, caller, loot_orgs, removal_root).await?;
    if source_proof.is_none() { return Err(notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION)); }
    if Some(item_id) == identity.ship_id && matches!(container, Container::Item(_)) {
        return Err(CallError::User { msg: messages::MSG_CAN_NOT_PLACE_ACTIVE_SHIP_IN_ANOTHER_HANGAR.into(), dict: vec![] });
    }
    let destination_endpoint = Endpoint { location, flag: destination_flag };
    let mut reachability = Reachability::capture(identity, db, world, space_system, &[source_endpoint, destination_endpoint]).await?;
    let secure_session = world.online_session(char_id).map(|session| session.session_id);
    let mut audience_endpoints = vec![source_endpoint, destination_endpoint];
    let destination_bay = shared_bay(sde, destination_endpoint, destination_ancestry.len(), |id| destination_ancestry.iter().find(|row| row.item_id == id));
    let destination_shared = destination_bay.is_some();
    let same = item.location_id == location && item.flag_id == destination_flag;
    let partial = !item.singleton && qty.is_some_and(|quantity| quantity > 0 && quantity < i64::from(item.quantity));
    let possible_take = !same && !partial && (source_bay.is_none() || source_bay != destination_bay)
        && (source_proof == Some(SourceProof::Shared)
            || matches!(&source_proof, Some(SourceProof::Corporate(..))) && item.owner_id != owner);
    let pending_snapshot = if possible_take {
        let preparation = super::super::combat::reload_recovery::TakePreparation::capture(db, sde, item_id).await?;
        audience_endpoints.extend_from_slice(preparation.endpoints());
        Some(preparation)
    } else { None };
    let destination_parent = if matches!(container, Container::Item(_)) && !corporate_destination {
        load_items(db, sde, ItemQuery::Id(location)).await.map_err(db_err)?.into_iter().next()
    } else { None };
    let audience = if source_proof == Some(SourceProof::Shared) || destination_shared {
        Some(super::notifications::Audience::capture(identity, db, world, space_system, &audience_endpoints).await?)
    } else { None };
    let sde = sde.clone();
    // An item is fitted only inside a real hull: a slot flag inside a cargo
    // container is a wrecked module's frozen slot, never a live fitting, so
    // departure, boundary and online machinery must not treat the container
    // parent as a ship. The already-captured ancestry is the parent's own
    // authoritative row.
    let source_parent = source_ancestry.iter().find(|row| row.item_id == item.location_id);
    let source_fitting = source_root.is_none() && is_fitting_flag(item.flag_id)
        && source_parent.and_then(|row| sde.types.get(row.type_id))
            .is_some_and(|ty| ty.category_id == Some(CATEGORY_SHIP));
    let active_ship = identity.ship_id;
    let identity = Identity { system_id: space_system, ..*identity };
    let container = container.clone();
    let sender_dispatch_src = sender.clone();
    let policy = super::super::effects::online::OnlinePolicy::from_identity(&identity, sender)?;
    let mut fence_owners = vec![item.owner_id, owner];
    if source_fitting {
        if let Some(parent) = source_parent { fence_owners.push(parent.owner_id); }
    }
    if is_fitting_flag(destination_flag) || destination_flag == FLAG_AUTOFIT {
        if let Some(parent) = destination_ancestry.iter().find(|row| row.item_id == location) { fence_owners.push(parent.owner_id); }
    }
    fence_owners.extend(source_ancestry.iter().chain(&destination_ancestry).map(|row| row.owner_id));
    fence_owners.extend(pending_snapshot.iter().flat_map(|preparation| preparation.pending()).map(|row| row.owner_id));
    fence_owners.sort_unstable();
    fence_owners.dedup();
    let fences = super::super::effects::online::capture_online_fences(world, &fence_owners).await;
    let hulls: Vec<_> = source_ancestry.iter().chain(&destination_ancestry)
        .filter(|row| sde.types.get(row.type_id).is_some_and(|ty| ty.category_id == Some(CATEGORY_SHIP)))
        .map(|row| row.item_id)
        .chain(pending_snapshot.iter().flat_map(|preparation| preparation.ships(&sde)))
        .chain((item.category_id == i64::from(CATEGORY_SHIP)).then_some(item.item_id))
        .filter(|ship| station.is_none() || fences.membership(*ship).is_some()).collect();
    let engage_ships: Vec<_> = hulls.iter()
        .filter_map(|&ship| fences.membership(ship).map(|(system, _)| (system, ship))).collect();
    let destination_fitting = matches!(container, Container::Item(_)) && classify_move_flag(item.category_id, destination_flag).1;
    // Only a real unauthorized-removal candidate claims the character's
    // single consequence slot; an authorized or consequence-free foreign
    // take and every ordinary move run the original path ungated. Whether
    // the frozen suspect consequence is actually owed binds inside the
    // transaction under the same locked facts the removal uses.
    let risky = matches!(source_proof, Some(SourceProof::ForeignLoot { consequence: Consequence::Suspect }));
    let (db_task, world_task) = (db.clone(), world.clone());
    // An in-space fit change needs a live depot facility, proved by the fresh
    // admission below once every resource the transaction consumes is held.
    // Charges never count as a refit.
    let refit_shape = station.is_none() && system.is_some()
        && item.category_id != i64::from(infinity_core::consts::CATEGORY_CHARGE)
        && (destination_fitting || source_fitting);
    let execute = move |loot_pending: Option<std::sync::Arc<crate::services::crimewatch::loot_completion::PendingLootConsequence>>| async move {
    let db = db_task;
    let world = &*world_task;
    let armed = super::super::combat::loaded::LoadedHolds::arm(world, &engage_ships, notify_error(messages::fitting::CHARGES_SETTLING)).await?;
    let _lock = infinity_economy::market::lock().await;
    let _ships = world.lock_ships(&hulls).await;
    let mut holds = super::super::combat::loaded::LoadedHolds::lock(world, armed, notify_error(messages::fitting::CHARGES_SETTLING)).await?;
    let settle = holds.settlement();
    let mut effective_item = vec![item];
    holds.project_items(&mut effective_item);
    let item = effective_item.pop().ok_or_else(|| notify_error(messages::INSUFFICIENT_ITEM_QUANTITY))?;
    let held = (holds.held(item.location_id), holds.held(location));
    // The organization authority the locked verdict uses is sampled again
    // under the read side of the same law fence, which blocks only rare
    // organization publications (law installs) for its span. It does not
    // freeze the scene; the verdict still re-checks the durable item and
    // rights rows under the transaction's own locks.
    let _law = crate::services::crimewatch::law::LawCold::acquire(world).await;
    let loot_orgs = if loot_orgs.is_some() && system.is_some() {
        let system = system.unwrap();
        Some(world.with(system, move |s| s.loot_orgs(char_id, loot_parent, infinity_core::time::filetime_now())).await
            .ok_or_else(|| notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION))??)
    } else { None };
    let (world_dispatch, sender_dispatch, pending_dispatch) = (world_task.clone(), sender_dispatch_src.clone(), loot_pending.clone());
    // Every resource the transaction consumes is now held; one fresh actor
    // turn refreshes this capture's depot facts at the turn's own clock:
    // a Take proof for a source root or an in-place relocation, an Add for a
    // foreign destination, and resolves the refit facility the shape
    // demands. A refresh the actor refuses stops the write here, and the
    // same refreshed facts serve every transaction retry.
    let mut depot_accessed: Vec<super::deployable_access::DepotObserved> = Vec::new();
    let mut facility = None;
    let mut depot_writes: Vec<(i64, super::deployable_access::DepotCapability)> = Vec::new();
    if system.is_some() && active_ship.is_some() {
        let source_depots: std::collections::HashSet<i64> = source_ancestry.iter()
            .filter(|row| sde.space_components.cargo_capacity(row.type_id).is_some())
            .map(|row| row.item_id).collect();
        depot_writes.extend(source_depots.iter().map(|&id| (id, super::deployable_access::DepotCapability::Take)));
        depot_writes.extend(destination_ancestry.iter()
            .filter(|row| sde.space_components.cargo_capacity(row.type_id).is_some())
            .map(|row| (row.item_id, if source_depots.contains(&row.item_id) {
                super::deployable_access::DepotCapability::Take
            } else { super::deployable_access::DepotCapability::Add })));
        depot_writes.sort_by_key(|&(id, capability)| (id, std::cmp::Reverse(capability as u8)));
        depot_writes.dedup_by_key(|write| write.0);
        let Some(found) = reachability.refresh_depots(world, &depot_writes, refit_shape).await
            else { return Err(notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION)) };
        facility = found;
        depot_accessed = depot_writes.iter()
            .filter_map(|&(id, _)| reachability.depot(id)).collect();
    }
    if let Some(observed) = facility { depot_accessed.push(observed); }
    depot_accessed.sort_by_key(|observed| observed.item_id);
    depot_accessed.dedup_by_key(|observed| observed.item_id);
    holds.may_execute();
    let result = db.transaction(
        move |tx, outbox: &mut Outbox<MoveEffect>| {
            let item = item.clone();
            let container = container.clone();
            let sde = sde.clone();
            let policy = policy.clone();
            let fences = fences.clone();
            let reachability = reachability.clone();
            let settle = settle.clone();
            let held = held;
            let audience = audience.clone();
            let mut pending_snapshot = pending_snapshot.as_ref().map(|preparation| preparation.fresh_attempt());
            let destination_ancestry = destination_ancestry.clone();
            let source_ancestry = source_ancestry.clone();
            let destination_parent = destination_parent.clone();
            let loot_pending = loot_pending.clone();
            Box::pin(async move {
                // The attempt's own fence serializes its commit with the
                // later proof; an already-journaled source is the exact
                // committed fact, so nothing is written again.
                if let Some(pending) = &loot_pending {
                    crate::dao::progress::fence_source(tx, &pending.key()).await.map_err(db_err)?;
                    if let Some(stored) = crate::dao::progress::source(tx, "business", &pending.key()).await.map_err(db_err)? {
                        let expected = pending.expected_event()
                            .ok_or_else(|| CallError::Internal(anyhow::anyhow!("loot consequence receipt missing its expected event")))?;
                        if !crate::progress::receipt_matches(&stored, &pending.source_key(), &expected)? {
                            return Err(CallError::Internal(anyhow::anyhow!("loot consequence receipt payload mismatch")));
                        }
                        let committed = match &stored.event {
                            crate::lua::events::GameEvent::ItemsMoved { item_id, .. } => *item_id,
                            _ => return Err(CallError::Internal(anyhow::anyhow!("loot consequence source is not ItemsMoved"))),
                        };
                        return Ok((Some(committed), Vec::new(), false, Vec::new()));
                    }
                }
                // Past the settled-fence read this is a new attempt: the
                // demonstrably rolled-back attempt's bound event is stale
                // work, so the fresh verdict binds the receipt again or
                // leaves none; a sealed receipt never reaches here.
                if let Some(pending) = &loot_pending { pending.begin_attempt(); }
                let flag = destination_flag;
                let destination_fitting = classify_move_flag(item.category_id, flag).1;
                use infinity_storage::dao::items::parent_locks::{LockRequest, LockStrength};
                let mut requests = vec![LockRequest { item_id: item.item_id, strength: LockStrength::Update }];
                requests.extend(infinity_service::items::custody::parent_requests(&sde,
                    source_ancestry.iter().chain(destination_ancestry.iter()).map(|row| (row.item_id, row.type_id)),
                    LockStrength::Update, LockStrength::Share)?);
                for row in source_ancestry.iter().filter(|row| row.item_id == item.location_id)
                    .chain(destination_ancestry.iter().filter(|row| row.item_id == location)) {
                    if infinity_service::items::custody::is_ordinary_container(&sde, row.type_id) {
                        requests.push(LockRequest { item_id: row.item_id, strength: LockStrength::Update });
                    }
                }
                if let Some(parent) = destination_parent.as_ref()
                    .filter(|parent| sde.space_components.cargo_capacity(parent.type_id).is_some())
                {
                    // The depot root itself joins the lock set: its capacity
                    // read and the parent guard both bind the same locked row.
                    requests.push(LockRequest { item_id: parent.item_id, strength: LockStrength::Update });
                }
                let ancestry_ids: Vec<_> = source_ancestry.iter().chain(&destination_ancestry)
                    .map(|row| row.item_id).collect();
                let lifecycle_roots = infinity_storage::dao::items::persistent_debris::by_roots(tx, &ancestry_ids).await.map_err(db_err)?;
                requests.extend(lifecycle_roots.keys().map(|&item_id| LockRequest { item_id, strength: LockStrength::Update }));
                // A whole singleton move carries its subtree: every descendant joins
                // the final request set before the first row lock, so the locked set
                // cannot grow afterwards. Share strength freezes each row.
                let subtree = if item.singleton {
                    inventory_dao::descendants(tx, &[item.item_id]).await.map_err(db_err)?
                } else { Vec::new() };
                requests.extend(subtree.iter().map(|id| LockRequest { item_id: *id, strength: LockStrength::Share }));
                if let Some(preparation) = &pending_snapshot {
                    requests.extend(preparation.closure().iter().chain(preparation.ancestors()).map(|id|
                        LockRequest { item_id: *id, strength: LockStrength::Update }));
                }
                let mut optional = Vec::new();
                if let Some(preparation) = &pending_snapshot {
                    let mut strict: std::collections::HashSet<_> = requests.iter().map(|request| request.item_id).collect();
                    strict.extend(preparation.refund().mandatory_ids());
                    optional = preparation.refund().candidate_ids().into_iter().filter(|id| !strict.contains(id)).collect();
                    requests.extend_from_slice(preparation.refund().requests());
                }
                let locks = infinity_service::items::custody::lock_items(tx, &sde, &requests, &optional).await?;
                settle.settle_in(tx, outbox).await?;
                if (!item.singleton && (infinity_service::inventory::is_cycle_cargo_flag(item.flag_id)
                    || infinity_service::inventory::is_cycle_cargo_flag(destination_flag)))
                    || source_fitting || pending_snapshot.is_some() {
                    settle.refresh_cargo_on_commit(outbox);
                }
                if item.singleton && super::secure::secure_type(&sde, item.type_id) {
                    super::secure::check(tx, item.item_id, item.owner_id, char_id, secure_session, super::secure::GENERAL).await?;
                }
                let mut can_before = Vec::new();
                for id in [item.location_id, location] {
                    if let Some(token) = reachability.depot_can(id) {
                        if can_before.iter().any(|(root, _, _)| *root == id) { continue; }
                        let root = infinity_storage::dao::items::loot_rights::root(tx, id).await.map_err(db_err)?
                            .ok_or_else(|| notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION))?;
                        can_before.push((id, root.empty, token));
                    }
                }
                let current_item = load_items(tx, &sde, ItemQuery::Id(item.item_id)).await.map_err(db_err)?.pop();
                if infinity_storage::dao::items::deliveries::ancestry(tx, item.location_id).await.map_err(db_err)? != source_ancestry
                    || infinity_storage::dao::items::deliveries::ancestry(tx, location).await.map_err(db_err)? != destination_ancestry
                    || !current_item.is_some_and(|row|
                        row.type_id == item.type_id && row.owner_id == item.owner_id && row.location_id == item.location_id
                        && row.flag_id == item.flag_id && row.quantity == item.quantity && row.singleton == item.singleton) {
                    return Err(notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION));
                }
                if !subtree.is_empty()
                    && inventory_dao::descendants(tx, &[item.item_id]).await.map_err(db_err)? != subtree {
                    return Err(notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION));
                }
                if let Some(preparation) = &pending_snapshot {
                    preparation.revalidate(tx).await?;
                    preparation.refund().revalidate(tx, &sde, &locks).await?;
                }
                let _parent_guard = destination_parent.as_ref().filter(|parent| parent.category_id != i64::from(CATEGORY_SHIP))
                    .map(|parent| super::destination::ParentSnapshot { item: parent.clone(), ancestry: destination_ancestry.clone() })
                    .map(|snapshot| super::destination::ParentGuard::revalidate(&locks, &[snapshot])).transpose()?;
                let (mut destination, mut custody, loot_owed) = authorize_move(tx, &sde, &identity, &reachability, &item, source, &container, Some(flag), true, loot_orgs).await?
                    .ok_or_else(|| notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION))?;
                if destination.location != location || destination.flag != destination_flag {
                    return Err(notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION));
                }
                let audience = match audience { Some(audience) => Some(audience.resolve(tx, &sde).await?), None => None };
                if custody == Custody::TakeSubtree {
                    if let Some(preparation) = &pending_snapshot { preparation.revalidate(tx).await?; }
                }
                let owner = destination.item_owner;
                if destination_fitting {
                    let hull = load_items(tx, &sde, ItemQuery::Id(location)).await.map_err(db_err)?.into_iter().next().ok_or_else(|| notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION))?;
                    if hull.owner_id != owner || hull.category_id != i64::from(CATEGORY_SHIP) || !hull.singleton
                        || (active_ship != Some(location) && !(station == Some(hull.location_id) && hull.flag_id == FLAG_HANGAR)) {
                        return Err(notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION));
                    }
                }
                let flag = if flag == FLAG_AUTOFIT && destination_fitting {
                    super::super::effects::fitting::free_slot(tx, sde.clone(), owner, location, item.item_id, item.type_id).await?
                        .ok_or_else(|| notify_error(messages::fitting::SLOTS))?
                } else { classify_move_flag(item.category_id, flag).0 };
                // An in-space fit change on the active ship (a module
                // arriving at a slot or leaving one) needs the live depot
                // facility proof sampled before this transaction; charges are
                // exempt exactly like the upstream refit gate.
                if station.is_none() && item.category_id != i64::from(infinity_core::consts::CATEGORY_CHARGE)
                    && (source_fitting || is_fitting_flag(flag))
                    && facility.is_none() {
                    return Err(notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION));
                }
                if custody == Custody::TakeSubtree && item.location_id == location && item.flag_id == flag {
                    destination.item_owner = item.owner_id;
                    custody = Custody::Preserve;
                }
                let owner = destination.item_owner;
                let take = if is_fitting_flag(flag) { Some(1) } else { qty }
                    .filter(|q| *q > 0 && !item.singleton && *q < i64::from(item.quantity));
                if custody == Custody::TakeSubtree && take.is_none() && pending_snapshot.is_none() {
                    return Err(notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION));
                }
                let departure = source_fitting && take.is_none() && (item.location_id != location || item.flag_id != flag || item.owner_id != owner);
                let leaving_fit = departure && (item.location_id != location || !is_fitting_flag(flag) || item.owner_id != owner);
                let online = leaving_fit && item.category_id == i64::from(infinity_core::consts::CATEGORY_MODULE)
                    && infinity_storage::dao::items::dogma::online(tx, item.location_id).await.map_err(db_err)?.iter().any(|entry| entry.item_id == item.item_id);
                let mut affected = Vec::new();
                if departure { affected.push((item.location_id, item.owner_id)); }
                if is_fitting_flag(flag) { affected.push((location, owner)); }
                affected.sort_unstable();
                affected.dedup_by_key(|entry| entry.0);
                let mut boundaries = Vec::new();
                for (ship, owner) in affected {
                    boundaries.push((ship, owner, super::super::effects::online::fitting::capture(tx, &sde, &fences, owner, ship).await?));
                }
                let bank_departure = if departure {
                    let before = super::super::combat::banks::snapshot(tx, item.location_id, &[item.item_id]).await?;
                    let master = super::super::combat::targeting_charges::master_for_member(tx, item.location_id, item.item_id).await?;
                    if !online {
                        let mut modules = super::super::combat::targeting_charges::bank(tx, item.location_id, master).await?;
                        if !modules.contains(&item.item_id) { modules.push(item.item_id); }
                        super::super::effects::online::queue_cleanup(outbox, &fences, item.location_id, modules);
                    }
                    let changed = super::super::combat::banks::remove_member(tx, item.location_id, item.item_id, master, false).await?;
                    Some((before, changed))
                } else { None };
                if online {
                    // A live mode record refuses the implicit offline step of
                    // unfitting before the online transition consumes it.
                    super::super::effects::active_cycle::removal_refusal(item.item_id)?;
                    super::super::effects::online::set_online_core(tx, &sde, &policy, outbox, &fences, item.location_id, item.item_id, false).await?;
                }
                // All movement resources are held. Recheck the real clock at
                // the final admission point before changing custody.
                let ancestor_ids: Vec<_> = source_ancestry.iter().chain(&destination_ancestry)
                    .map(|row| row.item_id).collect();
                let debris = infinity_storage::dao::items::persistent_debris::by_roots(tx, &ancestor_ids).await.map_err(db_err)?;
                let mut empty_before = Vec::new();
                for &root in debris.keys() {
                    if let Some(row) = infinity_storage::dao::items::loot_rights::root(tx, root).await.map_err(db_err)? {
                        empty_before.push((root, row.location_id, row.empty));
                    }
                }
                let now = infinity_core::time::filetime_now();
                if debris.values().any(|meta| meta.expires_at <= now) {
                    return Err(notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION));
                }
                destination.flag = flag;
                let actor = if audience.is_some() { char_id } else { destination.item_owner };
                let moved_id = move_core(tx, &sde, outbox, &item, &destination, take, custody, &locks, pending_snapshot.as_mut(), audience.as_ref(), actor).await?
                    .ok_or_else(|| notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION))?;
                for (root, system, before) in empty_before {
                    if let Some(row) = infinity_storage::dao::items::loot_rights::root(tx, root).await.map_err(db_err)? {
                        if row.empty != before { outbox.operation(MoveEffect::DebrisEmpty { system, root, empty: row.empty }); }
                    }
                }
                if let Some(audience) = &audience {
                    if let Some(moved) = load_items(tx, &sde, ItemQuery::Id(moved_id)).await.map_err(db_err)?.into_iter().next() {
                        if take.is_some() {
                            if let Some(left) = load_items(tx, &sde, ItemQuery::Id(item.item_id)).await.map_err(db_err)?.into_iter().next() {
                                audience.item_change(outbox, &item, &left, vec![(IX_STACK_SIZE, Value::Int(i64::from(item.quantity)))], char_id);
                            }
                            let created = Item { location_id: LOCATION_JUNKYARD, ..moved.clone() };
                            audience.item_change(outbox, &created, &moved, vec![(IX_LOCATION_ID, Value::Int(LOCATION_JUNKYARD))], char_id);
                        } else {
                            let mut change = vec![(IX_LOCATION_ID, Value::Int(item.location_id)), (IX_FLAG, Value::Int(i64::from(item.flag_id)))];
                            if item.owner_id != moved.owner_id { change.push((IX_OWNER_ID, Value::Int(item.owner_id))); }
                            audience.item_change(outbox, &item, &moved, change, char_id);
                        }
                    }
                }
                if is_fitting_flag(flag) {
                    super::super::effects::fitting::validate_fit(tx, sde.clone(), owner, location, moved_id).await?;
                }
                if let Some((before, true)) = bank_departure {
                    for stop in super::super::combat::banks::changes(tx, item.location_id, before).await? { outbox.operation(MoveEffect::Bank(stop)); }
                    outbox.notify_client("OnWeaponBanksChanged", vec![Value::Int(item.location_id), super::super::combat::banks(tx, item.location_id).await?]);
                }
                for (ship, owner, before) in boundaries {
                    let final_fit = super::super::effects::online::reconcile_core(tx, &sde, outbox, &fences, owner, ship).await?;
                    super::super::effects::online::fitting::finish(tx, before, final_fit, outbox).await?;
                }
                let changed = take.is_some() || item.location_id != location || item.flag_id != flag
                    || item.owner_id != owner || (is_fitting_flag(flag) && !item.singleton);
                if changed {
                    let event = crate::lua::events::GameEvent::ItemsMoved {
                        char_id, item_id: moved_id, from_location_id: item.location_id,
                        to_location_id: location, quantity: take.unwrap_or_else(|| infinity_service::item_volume::stack_size(item.singleton, item.quantity)),
                    };
                    match (&loot_pending, loot_owed) {
                        // Only the locked, actually-committed unauthorized
                        // removal binds the attempt's exact fact; an outcome
                        // the fresh verdict freed journals plainly instead.
                        (Some(pending), true) => {
                            pending.expect(event.clone());
                            outbox.event_from(pending.source_key(), event);
                        }
                        (None, true) => {
                            // The locked verdict stiffened after admission:
                            // no slot was claimed, so the removal is refused
                            // busy rather than committed without its owed
                            // consequence.
                            return Err(notify_error(messages::fitting::CHARGES_SETTLING));
                        }
                        _ => outbox.event(event),
                    }
                }
                let mut seed_sets = Vec::new();
                if held.0 && departure {
                    seed_sets.push((item.location_id, super::super::combat::loaded::seed_entries(tx, item.location_id, &[(item.item_id, item.flag_id)]).await?));
                }
                if held.1 && is_fitting_flag(flag) {
                    seed_sets.push((location, super::super::combat::loaded::seed_entries(tx, location, &[(moved_id, flag)]).await?));
                }
                let mut empty_changes = Vec::new();
                for (id, before, token) in can_before {
                    let after = infinity_storage::dao::items::loot_rights::root(tx, id).await.map_err(db_err)?
                        .ok_or_else(|| notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION))?.empty;
                    if before != after { empty_changes.push((id, after, token)); }
                }
                Ok((Some(moved_id), seed_sets, changed, empty_changes))
            })
        },
        move |value, outbox| {
            let world = world_dispatch.clone();
            let sender = sender_dispatch.clone();
            let loot_pending = pending_dispatch.clone();
            async move {
                // A committed theft publishes its original deadline before
                // any movement notice leaves; the witness records the real
                // committed item answer either way.
                let committed_item = match &value { (Some(id), _, _, _) => Some(*id), _ => None };
                if let Some(pending) = &loot_pending {
                    crate::services::crimewatch::loot_completion::committed(&world, pending, committed_item).await;
                }
                if let Some(system) = system {
                    for &(id, empty, token) in &value.3 {
                        world.with(system, move |actor| super::reachability::publish_can_empty(actor, id, token, empty)).await;
                    }
                }
                let world_notify = world.clone();
                dispatch_move(value, outbox, &world, move |notification| {
                    super::super::effects::online::dispatch_notification(notification, &world_notify, &sender, Some(char_id))
                })
            }
        },
    ).await;
    let seeds = match &result { Ok((_, seed_sets, _, _)) => seed_sets.clone(), _ => Vec::new() };
    let result = holds.finish(&db, world, result, &seeds).await;
    // Only a move that actually committed renews the accessed depots, and a
    // renewal that cannot apply must never make a committed move look rolled back.
    if result.as_ref().is_ok_and(|(_, _, changed, _)| *changed) {
        if let Some(system) = system {
            for observed in &depot_accessed {
                let _ = super::deployable_access::renew(world, system, observed).await;
            }
        }
    }
    result.map(|(moved, _, _, _)| moved)
    };
    match risky {
        // The risky attempt's claim, locked proof, slot install and business
        // completion all live inside the same owned finite task: caller
        // cancellation drops only this waiter, never the settlement.
        true => {
            let deadline = loot::suspect_deadline(infinity_core::time::filetime_now());
            let (done_tx, done_rx) = tokio::sync::oneshot::channel();
            tokio::spawn({
                let (db, world) = (db.clone(), world.clone());
                async move {
                    let result = crate::services::crimewatch::loot_completion::settle(
                        &db, &world, char_id, item_id, deadline,
                        move |pending| execute(Some(pending)),
                        |pending| pending.committed_witness().flatten().or_else(|| pending.expected_event()
                            .and_then(|event| match event {
                                crate::lua::events::GameEvent::ItemsMoved { item_id, .. } => Some(item_id),
                                _ => None,
                            })),
                    ).await;
                    let _ = done_tx.send(result);
                }
            });
            done_rx.await.map_err(|_| notify_error(messages::fitting::CHARGES_SETTLING))?
        }
        false => execute(None).await,
    }
}

/// Guarded movement primitive; `None` means no destination item was produced.
/// Selected endpoints require a fresh combined proof before this call. A whole
/// subtree take must first lock and revalidate its prepared closure and ancestors,
/// and settle with the resolved audience if shared refund viewers are relevant.
pub(in crate::services) async fn move_core<X: Send>(
    tx: &(impl Executor + ?Sized), sde: &Arc<Sde>, outbox: &mut Outbox<X>,
    item: &Item, destination: &Destination, take: Option<i64>, custody: Custody,
    locks: &infinity_storage::dao::items::parent_locks::LockedItems<'_>,
    preparation: Option<&mut super::super::combat::reload_recovery::TakePreparation>,
    audience: Option<&super::notifications::ResolvedAudience>, actor: i64,
) -> Result<Option<i64>, CallError> {
    let Destination { item_owner: owner, capacity_owner, location, flag } = *destination;
    // A hidden internal-modifier item is never a selected move root or a
    // destination flag; descendants still travel with their whole hull.
    if is_internal_modifier_flag(item.flag_id) || is_internal_modifier_flag(flag) {
        return Err(notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION));
    }
    let mut guarded = if take.is_none() && (item.singleton || custody == Custody::TakeSubtree) {
        inventory_dao::descendants(tx, &[item.item_id]).await.map_err(db_err)?
    } else { vec![item.item_id] };
    // A module with a live tracked activation record cannot leave its fitted
    // location: running or pending records refuse as activated, an unexpired
    // cooling record refuses with its remaining delay. Same-location
    // fitting-flag moves are not refused for ordinary cycles, but a live ship
    // mode additionally refuses a same-ship slot or owner change because the
    // admitted record binds the module's fitted identity.
    if is_fitting_flag(item.flag_id) && (item.location_id != location || !is_fitting_flag(flag)
        || (super::super::effects::active_cycle::mode_subject(item.item_id)
            && (item.flag_id != flag || item.owner_id != owner))) {
        super::super::effects::active_cycle::removal_refusal(item.item_id)?;
    }
    if !guarded.contains(&item.item_id) { return Err(notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION)); }
    guarded.push(location);
    if !infinity_storage::dao::trades::reserved(tx, &guarded).await.map_err(db_err)?.is_empty() {
        return Err(notify_error(messages::trade::TRADE_ITEM_RESERVED));
    }
    guarded.pop();
    if infinity_storage::dao::industry::has_active_blueprint_job(tx, &guarded).await.map_err(db_err)? {
        return Err(notify_error(messages::industry::BLUEPRINT_ACTIVE));
    }
    // Enacted corporation locks and pending vote-case reservations freeze blueprint
    // originals anywhere in the moving set; every moving row must already sit in
    // the caller's lock token at its requested strength.
    let blueprints = infinity_social::corps::item_locks::locked_blueprints(sde, locks, &guarded)?;
    infinity_social::corps::item_locks::ensure_mutable(tx, &blueprints).await?;
    if item.item_id == location || infinity_storage::dao::items::deliveries::ancestry(tx, location).await.map_err(db_err)?.iter().any(|row| row.item_id == item.item_id) {
        return Err(notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION));
    }
    let mut transfer_closure = Vec::new();
    let mut created = Vec::new();
    let previous_descendants = if custody == Custody::TakeSubtree && take.is_none() {
        let preparation = preparation.ok_or_else(|| notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION))?;
        if inventory_dao::descendants(tx, &[item.item_id]).await.map_err(db_err)? != preparation.closure()
            || preparation.closure().iter().any(|id| !locks.is_write_locked(*id)) {
            return Err(notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION));
        }
        let receipts = super::super::combat::reload_recovery::settle_subtree(tx, sde, outbox, item.item_id, location, actor, audience, locks, preparation).await?;
        created.extend(receipts.iter().filter_map(|receipt| receipt.created.as_ref().map(|row| row.item.item_id)));
        preparation.record_receipts(receipts);
        transfer_closure = inventory_dao::descendants(tx, &[item.item_id]).await.map_err(db_err)?;
        if preparation.closure().iter().any(|id| !transfer_closure.contains(id))
            || transfer_closure.iter().any(|id| !preparation.closure().contains(id) && !created.contains(id)) {
            return Err(notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION));
        }
        created.retain(|id| transfer_closure.contains(id));
        load_items(tx, sde, ItemQuery::Ids(&transfer_closure)).await.map_err(db_err)?
    } else { Vec::new() };
    let same_flag = item.location_id == location && item.flag_id == flag;
    let same_box = item.location_id == location && locks.row(location)
        .is_some_and(|parent| infinity_service::items::custody::is_ordinary_container(sde, parent.type_id));
    let fitting = is_fitting_flag(flag);
    let quantity = if same_flag && !same_box { i64::from(item.quantity) } else { i64::from(take.unwrap_or(item.quantity)) };
    let additions = [
        super::hold_storage::Addition { type_id: item.type_id, singleton: item.singleton || fitting, quantity },
        super::hold_storage::Addition { type_id: item.type_id, singleton: item.singleton, quantity: i64::from(item.quantity) - i64::from(take.unwrap_or(0)) },
    ];
    let count = if same_box && take.is_some() { 2 } else { 1 };
    let excluded = if same_flag || same_box { std::slice::from_ref(&item.item_id) } else { &[] };
    super::hold_storage::check_destination(tx, sde, capacity_owner, location, flag, &additions[..count],
        super::hold_storage::Replaced { items: excluded, reloads: &[] }, super::hold_storage::CapacitySource::Current).await?;
    let item_id = item.item_id;
    let corporate = corporate_custody(tx, Some(sde), item.item_id).await?.is_some();
    if let Some(q) = take {
        let id = split_stack(tx, sde, Some(locks), item, q, owner, location, flag, fitting).await?;
        if item.owner_id != owner && corporate {
            let left = Item { quantity: item.quantity - q, ..item.clone() };
            notify_corp_item_change(tx, outbox, &left, vec![(IX_STACK_SIZE, Value::Int(item.quantity as i64))]).await?;
        } else {
            notify_item_change(tx, sde, outbox, item_id, vec![(IX_STACK_SIZE, Value::Int(item.quantity as i64))]).await?;
        }
        let mut change = vec![(IX_LOCATION_ID, Value::Int(item.location_id)), (IX_FLAG, Value::Int(item.flag_id as i64))];
        if item.owner_id != owner { change.push((IX_OWNER_ID, Value::Int(item.owner_id))); }
        notify_item_change(tx, sde, outbox, id, change).await?;
        Ok(Some(id))
    } else {
        if item.owner_id != owner && corporate {
            let gone = Item { location_id: LOCATION_JUNKYARD, ..item.clone() };
            notify_corp_item_change(tx, outbox, &gone, vec![(IX_LOCATION_ID, Value::Int(item.location_id))]).await?;
        }
        let singleton = item.singleton || fitting;
        if !inventory_dao::move_item(tx, item, location, flag, owner, singleton).await.map_err(db_err)? {
            return Err(notify_error(messages::INSUFFICIENT_ITEM_QUANTITY));
        }
        if custody == Custody::TakeSubtree {
            infinity_storage::dao::items::transfers::hand_over(tx, &[infinity_storage::dao::items::transfers::Transfer { item_id, owner, location, flag }], &transfer_closure, locks, &created).await.map_err(db_err)?;
            for previous in previous_descendants.iter().filter(|row| row.item_id != item_id && row.owner_id != owner) {
                let gone = Item { location_id: LOCATION_JUNKYARD, ..previous.clone() };
                outbox.notify_pilot(previous.owner_id, "OnItemChange", vec![infinity_service::items::item_row(&gone),
                    Value::Dict(vec![(Value::Int(IX_LOCATION_ID), Value::Int(previous.location_id))]), Value::None]);
            }
        }
        let mut change = vec![(IX_LOCATION_ID, Value::Int(item.location_id)), (IX_FLAG, Value::Int(item.flag_id as i64))];
        if item.owner_id != owner { change.push((IX_OWNER_ID, Value::Int(item.owner_id))); }
        if singleton != item.singleton {
            change.push((IX_SINGLETON, Value::Bool(item.singleton)));
        }
        notify_item_change(tx, sde, outbox, item_id, change).await?;
        Ok(Some(item_id))
    }
}
