//! Move authorization: the source/destination proof set one move or batch
//! move evaluates: fresh ancestry, owner-bound bay permissions and sampled
//! physical reachability, plus the loot-rights verdict a foreign loot-root
//! removal owes. Persistent loss debris uses its outer lifecycle root even
//! when the selected item is nested; legacy containers keep their own rules.

use super::super::access::{Container}; use infinity_service::inventory::{corporate_custody, custody_allowed};
use super::super::destination::{Custody, Destination};
use super::super::reachability::{Endpoint, Reachability};
use super::{item_destination_flag, FLAG_AUTOFIT};
use infinity_core::consts::{CATEGORY_SHIP, CORP_HANGAR_DIVISIONS, FLAG_CARGO, FLAG_CORP_DELIVERIES, FLAG_CORP_SAG1, FLAG_HANGAR};
use infinity_storage::dao::items::loading::{Item, ItemQuery};
use infinity_storage::Executor;
use infinity_core::messages;
use infinity_sde::Sde;
use infinity_service::call::{db_err, notify_error, CallError}; use infinity_service::items::load_items;
use infinity_service::identity::Identity;
use crate::services::crimewatch::{loot, safety::Consequence};
use marshal::Value;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::services::inventory) enum SourceProof { Corporate(i64, i64, i32), Personal, ForeignLoot { consequence: Consequence }, Shared }

pub(in crate::services::inventory) fn shared_lineage<'a>(sde: &Sde, endpoint: Endpoint, len: usize, get: impl Fn(i64) -> Option<&'a infinity_storage::dao::items::deliveries::Ancestor>) -> bool {
    shared_bay(sde, endpoint, len, get).is_some()
}
/// Resolve the single persistent-loss root in a previously captured ancestry.
pub(super) async fn loss_root(ex: &(impl Executor + ?Sized), ids: &[i64]) -> Result<Option<i64>, CallError> {
    let roots = infinity_storage::dao::items::persistent_debris::by_roots(ex, ids).await.map_err(db_err)?;
    if roots.len() > 1 {
        return Err(notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION));
    }
    Ok(roots.into_keys().next())
}


pub(super) fn shared_bay<'a>(sde: &Sde, endpoint: Endpoint, len: usize, get: impl Fn(i64) -> Option<&'a infinity_storage::dao::items::deliveries::Ancestor>) -> Option<(i64, i32)> {
    let mut location = endpoint.location;
    let mut flag = endpoint.flag;
    for _ in 0..len {
        let Some(row) = get(location) else { break };
        if sde.types.get(row.type_id).is_some_and(|ty| ty.category_id == Some(CATEGORY_SHIP)) {
            return matches!(flag, infinity_core::consts::FLAG_FLEET_HANGAR | infinity_core::consts::FLAG_SHIP_HANGAR)
                .then_some((row.item_id, flag));
        }
        flag = row.flag_id;
        location = row.location_id;
    }
    None
}

pub(in crate::services::inventory) async fn authorized_source(ex: &(impl Executor + ?Sized), sde: &Sde, item: &Item, source: Option<i64>, char_id: i64, station: Option<i64>, system: Option<i64>, shared: bool, caller: Option<&loot::LootCaller>, orgs: Option<loot::LootOrgs>, debris_root: Option<i64>) -> Result<Option<SourceProof>, CallError> {
    if source.is_some_and(|id| id != item.location_id) { return Ok(None); }
    // Authored site roots never become movable inventory, even after hacking.
    if super::super::site_containers::group(item.group_id) { return Ok(None); }
    if debris_root.is_none() && shared && station.is_none() && system.is_some() { return Ok(Some(SourceProof::Shared)); }
    if debris_root.is_none() {
        if let Some((corp, location, flag)) = corporate_custody(ex, Some(sde), item.item_id).await? {
            if custody_allowed(ex, sde, item.item_id, char_id, station, true).await? != Some(true) {
                return Err(notify_error(messages::NO_CORPORATION_HANGAR_TAKE_ROLE));
            }
            return Ok(Some(SourceProof::Corporate(corp, location, flag)));
        }
    }
    if debris_root.is_none() && shared {
        return Ok(Some(SourceProof::Shared));
    }
    let Some(system) = system else {
        return Ok((debris_root.is_none() && item.owner_id == char_id).then_some(SourceProof::Personal));
    };
    if station.is_some() {
        return Ok((debris_root.is_none() && item.owner_id == char_id).then_some(SourceProof::Personal));
    }
    let parent_id = debris_root.unwrap_or(item.location_id);
    let Some(parent) = load_items(ex, sde, ItemQuery::Id(parent_id)).await.map_err(db_err)?.into_iter().next()
        else { return if debris_root.is_some() { Ok(None) } else { Ok((item.owner_id == char_id).then_some(SourceProof::Personal)) } };
    let group = i32::try_from(parent.group_id).unwrap_or(0);
    // The owner's deployed automatic hold may contain legally collected
    // foreign property. Its fresh Take capability is checked below with the
    // same lineage; taking it out uses ordinary subtree custody acquisition.
    if debris_root.is_none() && parent.owner_id == char_id && parent.singleton && parent.quantity == 1
        && parent.flag_id == 0 && sde.space_components.tractor(parent.type_id).is_some() {
        return Ok(Some(SourceProof::Shared));
    }
    if debris_root.is_some() && (!loot::is_loot_rights_group(group) || caller.is_none()) { return Ok(None); }
    // A `containerGroupsWithLootRights` parent binds the frozen tuple first:
    // the caller's own item inside a foreign root is still a real removal
    // under `CheckCanTakeItems`, never a personal-custody shortcut.
    if caller.is_some() && loot::is_loot_rights_group(group) {
        let Some(caller) = caller else { unreachable!() };
        let consequence = authorize_root_take(ex, sde, &parent, system, caller, orgs).await?;
        return Ok(Some(SourceProof::ForeignLoot { consequence }));
    }
    // Batch takes have no live CW2 organization sample. Do not turn a foreign
    // spew root into free loot merely because its site hack completed.
    if group == infinity_core::consts::GROUP_SPEW_CONTAINER && parent.owner_id != char_id && caller.is_none() { return Ok(None); }
    if item.owner_id == char_id { return Ok(Some(SourceProof::Personal)); }
    if parent.group_id == i64::from(infinity_core::consts::GROUP_WRECK)
        || super::super::site_containers::group(parent.group_id)
        || i32::try_from(parent.group_id).ok().is_some_and(|id| infinity_core::consts::CARGO_CONTAINER_GROUPS.contains(&id)) {
        // Every other foreign container keeps the original free-take rule.
        return Ok(Some(SourceProof::ForeignLoot { consequence: Consequence::None }));
    }
    Ok(None)
}

/// The locked outer root's exact CW2 verdict, shared by manual Take and whole-box Scoop.
pub(in crate::services) async fn authorize_root_take(
    ex: &(impl Executor + ?Sized), sde: &Sde, root: &Item, system: i64,
    caller: &loot::LootCaller, orgs: Option<loot::LootOrgs>,
) -> Result<Consequence, CallError> {
    if !i32::try_from(root.group_id).ok().is_some_and(loot::is_loot_rights_group) {
        // The hangar-container release menu also admits this legacy source;
        // CheckCanTakeItems does not impose CW2 on groups outside its list.
        if root.type_id == crate::services::ship::space_items::TYPE_HANGAR_CONTAINER
            || super::super::secure::secure_type(sde, root.type_id) {
            return Ok(Consequence::None);
        }
        return Err(notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION));
    }
    let stored = infinity_storage::dao::items::loot_rights::get(ex, root.item_id).await.map_err(db_err)?;
    if loot::has_rights(caller, root.owner_id, stored.as_ref().map(|stored| &stored.rights), false) {
        return Ok(Consequence::None);
    }
    let orgs = orgs.ok_or_else(|| notify_error(messages::fitting::CHARGES_SETTLING))?;
    let now = infinity_core::time::filetime_now();
    let system_security = sde.map.system(system).and_then(|row| row.security).unwrap_or(0.0);
    let freely = loot::freely_attackable(root.owner_id, caller, &orgs, system_security, loot::resident_security(root.owner_id), now);
    if loot::has_rights(caller, root.owner_id, stored.as_ref().map(|stored| &stored.rights), freely) {
        return Ok(Consequence::None);
    }
    let wormhole = loot::is_wormhole_system(system);
    let assessment = loot::assessment(system_security > 0.0, wormhole, false, !wormhole);
    let level = crate::services::crimewatch::safety::current(caller.character)
        .map_err(|_| notify_error(messages::crimewatch::SAFETY_UNAVAILABLE))?;
    crate::services::crimewatch::safety::check(level, assessment.required)
        .map_err(|_| notify_error(messages::crimewatch::SAFETY_PREVENTS_ACTION))?;
    Ok(assessment.consequence)
}

pub(in crate::services::inventory) async fn authorized_destination(ex: &(impl Executor + ?Sized), sde: &Sde, container: &Container, flag: Option<i32>, char_id: i64, station: Option<i64>, corporation: Option<i64>) -> Result<Option<(i64, i64, i32, bool)>, CallError> {
    // Project deposits must allocate through the whole-batch project adapter.
    if matches!(flag, Some(FLAG_CORP_DELIVERIES | infinity_core::consts::FLAG_CORP_GOAL_DELIVERIES | infinity_core::consts::FLAG_CAPSULEER_DELIVERIES)) { return Ok(None); }
    match container {
        Container::Deliveries { .. } => Ok(None),
        Container::Hangar { station_id, owner_id } => {
            if *owner_id != char_id || station != Some(*station_id) { return Ok(None); }
            Ok(Some((*station_id, *owner_id, flag.filter(|f| *f != FLAG_AUTOFIT).unwrap_or(FLAG_HANGAR), false)))
        }
        Container::Item(id) => {
            if let Some(corp) = infinity_service::inventory::office_owner(ex, *id).await? {
                if corporation != Some(corp) {
                    return Err(CallError::User { msg: messages::MSG_CUSTOM_NOTIFY.into(), dict: vec![("notify".into(), Value::unicode(messages::NOT_YOUR_CORPORATION_HANGAR))] });
                }
                // Deposits into a corporation office require a currently active lease.
                let active = infinity_storage::dao::offices::get(ex, *id).await.map_err(db_err)?
                    .is_some_and(|lease| lease.is_active(infinity_core::time::filetime_now()));
                if !active { return Ok(None); }
                let sag = FLAG_CORP_SAG1;
                return Ok(Some((*id, corp, flag.filter(|f| (sag..sag + CORP_HANGAR_DIVISIONS).contains(f)).unwrap_or(sag), true)));
            }
            let Some(item) = load_items(ex, sde, ItemQuery::Id(*id)).await.map_err(db_err)?.into_iter().next() else { return Ok(None) };
            let office_corporate = corporate_custody(ex, Some(sde), *id).await?.is_some();
            let space_corporate = !office_corporate && station.is_none() && item.singleton && item.quantity == 1
                && super::super::secure::secure_type(sde, item.type_id)
                && infinity_service::corporation::is_player_corp(item.owner_id)
                && corporation == Some(item.owner_id)
                && infinity_service::corporation::load(ex, char_id).await?
                    .is_some_and(|authority| authority.live && authority.corporation == item.owner_id);
            if super::super::audit::is_audit(sde, item.type_id) {
                if infinity_service::inventory::custody_allowed(ex, sde, *id, char_id, station, true).await? == Some(false) { return Err(notify_error(messages::NO_CORPORATION_HANGAR_TAKE_ROLE)); }
                let flag = super::super::audit::added_flag(ex, sde, *id, FLAG_CARGO).await?;
                return Ok(Some((*id, if office_corporate { item.owner_id } else { char_id }, flag, office_corporate || space_corporate)));
            }
            if office_corporate { return Ok(None); }
            if space_corporate {
                let Some(flag) = item_destination_flag(item.category_id, flag) else { return Ok(None) };
                return Ok(Some((*id, char_id, flag, true)));
            }
            // A published Mobile Homes depot admits only its own cargo bay:
            // the singleton root's flag is always cargo, never a slot, and a
            // malformed or packaged row refuses the deployment use outright.
            if sde.space_components.cargo_capacity(item.type_id).is_some() {
                if !item.singleton || item.quantity != 1 || item.flag_id != 0 { return Ok(None); }
                return Ok((flag.is_none() || flag == Some(FLAG_CARGO)).then_some((*id, char_id, FLAG_CARGO, false)));
            }
            let Some(flag) = item_destination_flag(item.category_id, flag) else { return Ok(None) };
            // Foreign parents are provisional here; the combined reachability
            // and shared-lineage proof below decides whether they are usable.
            Ok(Some((*id, char_id, flag, false)))
        }
    }
}

/// Resolve and authorize a selected destination. `None` means denial or staleness.
pub(in crate::services) async fn authorize_destination(
    ex: &(impl Executor + ?Sized), sde: &Sde, identity: &Identity, reachability: &Reachability,
    container: &Container, flag: Option<i32>,
) -> Result<Option<Destination>, CallError> {
    let Some((location, owner, flag, corporate)) = authorized_destination(ex, sde, container, flag,
        identity.char_id, identity.station_id, (identity.corp_id != 0).then_some(identity.corp_id)).await? else { return Ok(None) };
    let endpoint = Endpoint { location, flag };
    let checked = reachability.inspect_many(ex, sde, &[endpoint]).await?;
    Ok(finish_destination(sde, identity, &checked, (location, owner, flag, corporate)))
}

fn finish_destination(
    sde: &Sde, identity: &Identity, checked: &super::super::reachability::CheckedEndpoints,
    (location, owner, flag, corporate): (i64, i64, i32, bool),
) -> Option<Destination> {
    let endpoint = Endpoint { location, flag };
    if !checked.admitted[0] { return None; }
    // The shared proof admits reads against a reinforced or deploying depot;
    // a write additionally needs the Add capability at the same sampled facts
    // using the capture's own refresh clock, or now when it was never refreshed.
    if checked.depot_root(location).is_some_and(|observed|
        !super::super::deployable_access::admit(&observed, identity.char_id,
            super::super::deployable_access::DepotCapability::Add, checked.depot_clock())) {
        return None;
    }
    let lineage = checked.lineage(location);
    let shared = lineage.is_some_and(|rows| shared_lineage(sde, endpoint, rows.len(), |id| rows.get(&id)));
    let parent = lineage.and_then(|rows| rows.get(&location));
    if !corporate && parent.is_some_and(|row| row.owner_id != identity.char_id) && !shared { return None; }
    let capacity_owner = parent.map_or(owner, |row| row.owner_id);
    Some(Destination { item_owner: owner, capacity_owner, location, flag })
}

pub(in crate::services) async fn authorize_cold_destination(
    ex: &(impl Executor + ?Sized), sde: &Sde, capture: &super::super::reachability::ColdOwnCapture,
) -> Result<Option<Destination>, CallError> {
    let identity = capture.identity();
    let Some(ship) = identity.ship_id else { return Ok(None) };
    let current = infinity_storage::dao::characters::ship::current(ex, identity.char_id).await.map_err(db_err)?;
    if current.is_none_or(|row| row.station.is_some() || row.system != identity.system_id
        || row.ship != Some(ship) || row.corporation != identity.corp_id) { return Ok(None); }
    let Some(destination) = authorized_destination(ex, sde, &Container::Item(ship), Some(FLAG_CARGO),
        identity.char_id, None, (identity.corp_id != 0).then_some(identity.corp_id)).await? else { return Ok(None) };
    let checked = capture.inspect(ex, sde).await?;
    Ok(finish_destination(sde, &identity, &checked, destination))
}

fn same_item_snapshot(current: &Item, item: &Item) -> bool {
    current.owner_id == item.owner_id && current.location_id == item.location_id && current.flag_id == item.flag_id
        && current.type_id == item.type_id && current.singleton == item.singleton && current.quantity == item.quantity
}

fn checked_bay(sde: &Sde, checked: &super::super::reachability::CheckedEndpoints, endpoint: Endpoint) -> Option<(i64, i32)> {
    checked.lineage(endpoint.location).and_then(|rows| shared_bay(sde, endpoint, rows.len(), |id| rows.get(&id)))
}

fn checked_destination(
    sde: &Sde, identity: &Identity, checked: &super::super::reachability::CheckedEndpoints,
    item: &Item, proof: &SourceProof, source_bay: Option<(i64, i32)>, destination: (i64, i64, i32, bool),
) -> Option<(Destination, Custody)> {
    let (location, mut owner, flag, corporate) = destination;
    let endpoint = Endpoint { location, flag };
    // The depot write authority is the capture's fresh sampled facts at its
    // own refresh clock: relocating inside the same depot is the shared
    // in-place take, a foreign arrival is an Add, and a take leaving the
    // depot needs the Take capability on its source root.
    let destination_depot = checked.depot_root(location);
    let source_depot = checked.depot_root(item.location_id);
    if let Some(observed) = destination_depot {
        let required = if source_depot.is_some_and(|s| s.item_id == observed.item_id) {
            super::super::deployable_access::DepotCapability::Take
        } else { super::super::deployable_access::DepotCapability::Add };
        if !super::super::deployable_access::admit(&observed, identity.char_id, required, checked.depot_clock()) { return None; }
    }
    if let Some(observed) = source_depot {
        if destination_depot.is_none_or(|d| d.item_id != observed.item_id)
            && !super::super::deployable_access::admit(&observed, identity.char_id,
                super::super::deployable_access::DepotCapability::Take, checked.depot_clock()) {
            return None;
        }
    }
    let rows = checked.lineage(location);
    let destination_bay = checked_bay(sde, checked, endpoint);
    let parent = rows.and_then(|rows| rows.get(&location));
    if !corporate && parent.is_some_and(|row| row.owner_id != identity.char_id) && destination_bay.is_none() { return None; }
    let same = item.location_id == location && item.flag_id == flag;
    let same_bay = source_bay.is_some() && source_bay == destination_bay;
    if !corporate && (same && source_bay.is_some() || same_bay || source_bay.is_none() && destination_bay.is_some() && item.owner_id == identity.char_id) {
        owner = item.owner_id;
    }
    let capacity_owner = parent.map_or(owner, |row| row.owner_id);
    let custody = if !same && !same_bay && (*proof == SourceProof::Shared || matches!(proof, SourceProof::Corporate(..)) && item.owner_id != owner) {
        Custody::TakeSubtree
    } else { Custody::Preserve };
    Some((Destination { item_owner: owner, capacity_owner, location, flag }, custody))
}

/// Authorize both selected endpoints with one fresh physical and ACL proof.
/// `None` means denial or staleness; it is not a successful no-op. The third
/// element reports whether the admitted removal is an unauthorized foreign-
/// loot take owing its suspect consequence, always `false` for the
/// `loot_rights=false` safety-unrelated paths.
pub(in crate::services) async fn authorize_move(
    ex: &(impl Executor + ?Sized), sde: &Sde, identity: &Identity, reachability: &Reachability,
    item: &Item, source: Option<i64>, container: &Container, flag: Option<i32>, loot_rights: bool, orgs: Option<loot::LootOrgs>,
) -> Result<Option<(Destination, Custody, bool)>, CallError> {
    if infinity_storage::dao::skyhooks::custody(ex, &[item.item_id]).await.map_err(db_err)?
        || infinity_storage::dao::mercenary_dens::custody(ex, &[item.item_id]).await.map_err(db_err)?
        || infinity_storage::dao::sov_upgrades::custody(ex, &[item.item_id]).await.map_err(db_err)? { return Ok(None); }
    let Some(current) = load_items(ex, sde, ItemQuery::Id(item.item_id)).await.map_err(db_err)?.into_iter().next() else { return Ok(None) };
    if !same_item_snapshot(&current, item) { return Ok(None) };
    let Some(destination) = authorized_destination(ex, sde, container, flag,
        identity.char_id, identity.station_id, (identity.corp_id != 0).then_some(identity.corp_id)).await? else { return Ok(None) };
    let source_endpoint = Endpoint { location: item.location_id, flag: item.flag_id };
    let checked = reachability.inspect_mixed(ex, sde, &[source_endpoint, Endpoint { location: destination.0, flag: destination.2 }], &[true, false]).await?;
    if checked.admitted.iter().any(|allowed| !allowed) { return Ok(None); }
    let source_root = checked.loss_root(item.location_id)?;
    let destination_root = checked.loss_root(destination.0)?;
    let same_root = source_root.is_some() && source_root == destination_root;
    let removal_root = if same_root { None } else { source_root };
    let source_bay = checked_bay(sde, &checked, source_endpoint);
    let loot_caller = (removal_root.is_some() || loot_rights && !same_root).then(|| loot::caller(sde, identity));
    let Some(proof) = authorized_source(ex, sde, item, source, identity.char_id, identity.station_id, identity.system_id,
        source_bay.is_some(), loot_caller.as_ref(), orgs, removal_root).await? else { return Ok(None) };
    let owed = matches!(proof, SourceProof::ForeignLoot { consequence: Consequence::Suspect });
    if owed && !loot_rights { return Ok(None); }
    Ok(checked_destination(sde, identity, &checked, item, &proof, source_bay, destination).map(|(d, c)| (d, c, owed)))
}

/// Authorize a batch atomically using one current-row read and one endpoint proof.
/// Results retain input order; `None` means that at least one item was denied or stale.
pub(in crate::services) async fn authorize_moves(
    ex: &(impl Executor + ?Sized), sde: &Sde, identity: &Identity, reachability: &Reachability,
    items: &[Item], source: Option<i64>, container: &Container, flag: Option<i32>,
) -> Result<Option<Vec<(Destination, Custody)>>, CallError> {
    let ids: Vec<_> = items.iter().map(|item| item.item_id).collect();
    if infinity_storage::dao::skyhooks::custody(ex, &ids).await.map_err(db_err)?
        || infinity_storage::dao::mercenary_dens::custody(ex, &ids).await.map_err(db_err)?
        || infinity_storage::dao::sov_upgrades::custody(ex, &ids).await.map_err(db_err)? { return Ok(None); }
    let current = load_items(ex, sde, ItemQuery::Ids(&ids)).await.map_err(db_err)?;
    let current: std::collections::HashMap<_, _> = current.iter().map(|item| (item.item_id, item)).collect();
    if items.iter().any(|item| current.get(&item.item_id).is_none_or(|row| !same_item_snapshot(row, item))) { return Ok(None); }
    let Some(destination) = authorized_destination(ex, sde, container, flag,
        identity.char_id, identity.station_id, (identity.corp_id != 0).then_some(identity.corp_id)).await? else { return Ok(None) };
    let mut endpoints = Vec::with_capacity(items.len() + 1);
    endpoints.push(Endpoint { location: destination.0, flag: destination.2 });
    endpoints.extend(items.iter().map(|item| Endpoint { location: item.location_id, flag: item.flag_id }));
    let mut sources = vec![true; endpoints.len()];
    sources[0] = false;
    let checked = reachability.inspect_mixed(ex, sde, &endpoints, &sources).await?;
    if checked.admitted.iter().any(|allowed| !allowed) { return Ok(None); }
    let destination_root = checked.loss_root(destination.0)?;
    let mut proofs = std::collections::HashMap::new();
    let mut result = Vec::with_capacity(items.len());
    for item in items {
        let endpoint = Endpoint { location: item.location_id, flag: item.flag_id };
        let source_bay = checked_bay(sde, &checked, endpoint);
        let key = (item.location_id, item.flag_id, item.owner_id);
        if !proofs.contains_key(&key) {
            let source_root = checked.loss_root(item.location_id)?;
            let removal_root = if source_root.is_some() && source_root == destination_root { None } else { source_root };
            let caller = removal_root.map(|_| loot::caller(sde, identity));
            let Some(proof) = authorized_source(ex, sde, item, source, identity.char_id, identity.station_id, identity.system_id,
                source_bay.is_some(), caller.as_ref(), None, removal_root).await? else { return Ok(None) };
            if matches!(proof, SourceProof::ForeignLoot { consequence: Consequence::Suspect }) { return Ok(None); }
            proofs.insert(key, proof);
        }
        let Some(value) = checked_destination(sde, identity, &checked, item, &proofs[&key], source_bay, destination) else { return Ok(None) };
        result.push(value);
    }
    Ok(Some(result))
}
