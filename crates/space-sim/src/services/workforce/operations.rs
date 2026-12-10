//! Live workforce authority, reciprocal endpoint configuration and retained reads.
//! Mirrors workforceController and external_messenger; uses shared corporation
//! permissions, Hub snapshots and network transactions, never client role masks.
use std::collections::{BTreeMap, BTreeSet};
use infinity_service::{call::{CallError, db_err, notify_error}, identity::Identity, corporation as permissions};
use infinity_storage::{Executor, dao::{alliances, sovereignty::{workforce as dao, structures::{self, HubRow}}}};
use crate::{db::outbox::{Outbox, dispatch_world}, lua};
use super::{Resources, model::{Configuration, State, HubView}, network::{self, Prepared}};
fn refused() -> CallError { notify_error(infinity_core::messages::INSUFFICIENT_ROLE_FOR_OPERATION) }
async fn access(ex: &(impl Executor + ?Sized), identity: Identity, hub: i64, manage: bool) -> Result<HubRow, CallError> {
    let structure = structures::read(ex, hub).await.map_err(db_err)?.ok_or_else(refused)?;
    let snapshot = structures::snapshots(ex, Some(structure.system_id), None).await.map_err(db_err)?.into_iter().find(|h| h.structure.item_id == hub).ok_or_else(refused)?;
    let authority = permissions::load(ex, identity.char_id).await?.ok_or_else(refused)?;
    let membership = alliances::live_corporation_alliances(ex, &[authority.corporation]).await.map_err(db_err)?.into_iter().next().and_then(|r| r.alliance_id);
    if !authority.live || snapshot.system.alliance_id.is_none() || membership != snapshot.system.alliance_id || snapshot.system.claim_corporation_id != Some(snapshot.owner_id) { return Err(refused()); }
    if manage && !permissions::allows(&authority, snapshot.owner_id, infinity_core::consts::ROLE_STATION_MANAGER) { return Err(refused()); }
    Ok(snapshot)
}
pub async fn get_configuration(resources: Resources, identity: Identity, hub: i64) -> Result<Configuration, CallError> {
    let hub = access(&resources.db, identity, hub, false).await?;
    Ok(network::read(&resources.db, &hub).await?.0)
}
pub async fn get_state(resources: Resources, identity: Identity, hub: i64) -> Result<State, CallError> {
    let hub = access(&resources.db, identity, hub, false).await?;
    Ok(network::read(&resources.db, &hub).await?.1)
}
pub async fn get_networkable_hubs(resources: Resources, identity: Identity, hub: i64) -> Result<Vec<HubView>, CallError> {
    let hub = access(&resources.db, identity, hub, false).await?;
    let peers = structures::snapshots(&resources.db, None, hub.system.alliance_id).await.map_err(db_err)?;
    let corps: Vec<_> = peers.iter().map(|h| h.owner_id).collect();
    let membership: BTreeMap<_, _> = alliances::live_corporation_alliances(&resources.db, &corps).await.map_err(db_err)?.into_iter().map(|r| (r.corporation_id, r.alliance_id)).collect();
    let peers: Vec<_> = peers.into_iter().filter(|h| membership.get(&h.owner_id) == Some(&h.system.alliance_id)).collect();
    let ids: Vec<_> = peers.iter().map(|h| h.structure.item_id).collect();
    let rows = dao::list(&resources.db, &ids).await.map_err(db_err)?;
    let mut configs = BTreeMap::new(); let mut result = Vec::with_capacity(peers.len());
    for peer in &peers {
        let (configuration, state) = network::decode(&rows, peer)?;
        configs.insert(peer.system.system_id, configuration.clone());
        result.push(HubView { hub: peer.structure.item_id, system: peer.system.system_id, configuration, state });
    }
    let routes = network::routes(&resources.sde, &peers, &configs, hub.system.system_id);
    result.retain(|h| routes.contains_key(&h.system));
    Ok(result)
}
/// One edited Hub updates reciprocal endpoints in the very same transaction.
fn configure_endpoints(locked: &mut network::Locked, system: i64, configuration: &Configuration, max_sources: i64) -> Result<(), CallError> {
    let peers: BTreeSet<_> = locked.hubs.iter().filter(|h| h.system.alliance_id == locked.hubs.iter().find(|h| h.system.system_id == system).and_then(|h| h.system.alliance_id) && h.system.claim_corporation_id == Some(h.owner_id) && h.system.system_id != system).map(|h| h.system.system_id).collect();
    if let Configuration::Import { sources } = configuration {
        if i64::try_from(sources.len()).map_err(db_err)? > max_sources || sources.iter().copied().collect::<BTreeSet<_>>().len() != sources.len() { return Err(refused()); }
        for source in sources {
            if !peers.contains(source) || !matches!(locked.configurations.get(source), Some(Configuration::Export { .. })) { return Err(refused()); }
            if locked.before_state(*source).is_some_and(|state| matches!(state, State::Export { destination: Some(dest), .. } if *dest != system)) { return Err(refused()); }
        }
    }
    if let Configuration::Export { destination, amount } = configuration {
        if *amount < 0 || destination.is_some_and(|d| !peers.contains(&d)) { return Err(refused()); }
        if let Some(Configuration::Import { sources }) = destination.and_then(|d| locked.configurations.get(&d)) {
            if !sources.contains(&system) && i64::try_from(sources.len()).map_err(db_err)? >= max_sources { return Err(refused()); }
        }
    }
    let previous = locked.configurations.get(&system).cloned().ok_or_else(refused)?;
    if let Configuration::Import { sources } = previous {
        for source in sources {
            if matches!(configuration, Configuration::Import { sources } if sources.contains(&source)) { continue; }
            if let Some(Configuration::Export { destination, .. }) = locked.configurations.get_mut(&source) {
                if *destination == Some(system) { *destination = None; }
            }
        }
    }
    let except = match configuration { Configuration::Export { destination, .. } => *destination, _ => None };
    for (&peer, selected) in &mut locked.configurations {
        if peer != system && Some(peer) != except {
            if let Configuration::Import { sources } = selected { sources.retain(|s| *s != system); }
        }
    }
    locked.configurations.insert(system, configuration.clone());
    if let Configuration::Import { sources } = configuration {
        for source in sources {
            for (&peer, selected) in &mut locked.configurations {
                if peer != system {
                    if let Configuration::Import { sources } = selected { sources.retain(|s| s != source); }
                }
            }
            if let Some(Configuration::Export { destination, .. }) = locked.configurations.get_mut(source) { *destination = Some(system); }
        }
    }
    if let Configuration::Export { destination: Some(destination), .. } = configuration {
        if let Some(Configuration::Import { sources }) = locked.configurations.get_mut(destination) {
            if !sources.contains(&system) { sources.push(system); sources.sort_unstable(); }
        }
    }
    Ok(())
}
pub async fn configure(resources: Resources, identity: Identity, hub: i64, configuration: Configuration) -> Result<(), CallError> {
    let expected = access(&resources.db, identity, hub, true).await?;
    let pin = lua::content_policy("workforce")?;
    let limit = pin.workforce().ok_or_else(refused)?.max_import_sources;
    let definitions = lua::current_sov_resources()?;
    let prepared = Prepared::prepare(&resources.db, &[expected.system.system_id]).await?;
    let _admission = lua::admit_content(&pin)?;
    let world = resources.world.clone();
    resources.db.transaction(|tx, outbox: &mut Outbox| {
        let (prepared, expected, configuration, definitions, sde) = (prepared.clone(), expected.clone(), configuration.clone(), definitions.clone(), resources.sde.clone());
        Box::pin(async move {
            if !prepared.admit(tx, &[], &[expected.owner_id], &[identity.char_id]).await? { return Err(refused()); }
            let current = access(tx, identity, hub, true).await?;
            if current != expected { return Err(crate::services::sovereignty::stale_error()); }
            let mut locked = prepared.prelock(tx).await?;
            configure_endpoints(&mut locked, current.system.system_id, &configuration, limit)?;
            locked.reconcile(tx, outbox, &sde, &definitions).await
        })
    }, |value, outbox| async move { dispatch_world(value, outbox, &world) }).await
}
