//! Deterministic alliance Hub routing and two-phase transaction boundaries.
//! Mirrors workforce/client state and map reachability. Reads real Hub snapshots,
//! sov_workforce and active skyhooks; no stockpiling or recurring SQL work.
use std::{collections::{BTreeMap, BTreeSet, VecDeque}, sync::Arc};
use infinity_storage::{Executor, dao::{alliances, sovereignty::{structures::{self, HubRow}, systems, workforce as dao}}};
use infinity_service::call::{CallError, db_err};
use crate::{db::outbox::Outbox, lua::content::sov_infrastructure::Definitions};
use super::model::{Configuration, State};

#[derive(Clone)]
pub(crate) struct Prepared {
    hubs: Vec<HubRow>,
    alliances: BTreeSet<i64>,
    systems: BTreeSet<i64>,
}
pub(crate) struct Locked {
    pub(super) hubs: Vec<HubRow>,
    pub(super) configurations: BTreeMap<i64, Configuration>,
    before: BTreeMap<i64, (Configuration, State)>,
    persisted: BTreeMap<i64, dao::Row>,
}
fn stale() -> CallError { crate::services::sovereignty::stale_error() }
fn eligible(hub: &HubRow) -> bool {
    hub.system.alliance_id.is_some() && hub.system.claim_corporation_id == Some(hub.owner_id)
}
impl Prepared {
    /// Capture every same-alliance candidate, including inactive/disconnected Hubs.
    /// A newly claimed Hub or changed membership invalidates this complete set.
    pub(crate) async fn prepare(ex: &(impl Executor + ?Sized), seeds: &[i64]) -> Result<Self, CallError> {
        let all = structures::snapshots(ex, None, None).await.map_err(db_err)?;
        let alliances: BTreeSet<_> = all.iter().filter(|h| seeds.contains(&h.system.system_id)).filter_map(|h| h.system.alliance_id).collect();
        let hubs: Vec<_> = all.into_iter().filter(|h| seeds.contains(&h.system.system_id) || h.system.alliance_id.is_some_and(|a| alliances.contains(&a))).collect();
        let systems = seeds.iter().copied().chain(hubs.iter().map(|h| h.system.system_id)).collect();
        Ok(Self { hubs, alliances, systems })
    }
    /// A neutral Hub's proposed claimant is not present in its old snapshot.
    pub(crate) async fn include_alliance(mut self, ex: &(impl Executor + ?Sized), alliance: i64) -> Result<Self, CallError> {
        let mut hubs: BTreeMap<_, _> = self.hubs.into_iter().map(|h| (h.system.system_id, h)).collect();
        for hub in structures::snapshots(ex, None, Some(alliance)).await.map_err(db_err)? {
            self.systems.insert(hub.system.system_id);
            hubs.insert(hub.system.system_id, hub);
        }
        self.hubs = hubs.into_values().collect();
        self.alliances.insert(alliance);
        Ok(self)
    }
    pub(crate) fn merge(prepared: impl Iterator<Item = Self>) -> Self {
        let mut hubs = BTreeMap::new();
        let mut alliances = BTreeSet::new();
        let mut systems = BTreeSet::new();
        for plan in prepared {
            for hub in plan.hubs { hubs.insert(hub.system.system_id, hub); }
            alliances.extend(plan.alliances);
            systems.extend(plan.systems);
        }
        Self { hubs: hubs.into_values().collect(), alliances, systems }
    }
    pub(crate) async fn admit(&self, ex: &(impl Executor + ?Sized), alliances: &[i64], corporations: &[i64], characters: &[i64]) -> Result<bool, CallError> {
        let alliances: Vec<_> = self.alliances.iter().copied().chain(alliances.iter().copied()).collect::<BTreeSet<_>>().into_iter().collect();
        infinity_storage::dao::corporations::registry::lock_admission(ex, &alliances, corporations, characters).await.map_err(db_err)
    }
    pub(crate) async fn needs_resources(&self, ex: &(impl Executor + ?Sized)) -> Result<bool, CallError> {
        let ids: Vec<_> = self.hubs.iter().map(|h| h.structure.item_id).collect();
        Ok(dao::list(ex, &ids).await.map_err(db_err)?.iter().any(|r| r.mode == "export")
            || infinity_storage::dao::sov_upgrades::any(ex, &ids).await.map_err(db_err)?)
    }
    /// Canonical organization/policy admission precedes this; no structure,
    /// network, skyhook or inventory lock may precede these ordered system locks.
    pub(crate) async fn prelock(&self, ex: &(impl Executor + ?Sized)) -> Result<Locked, CallError> {
        for &system in &self.systems { systems::lock(ex, system).await.map_err(db_err)?; }
        let actual: Vec<_> = structures::snapshots(ex, None, None).await.map_err(db_err)?.into_iter()
            .filter(|h| self.systems.contains(&h.system.system_id) || h.system.alliance_id.is_some_and(|a| self.alliances.contains(&a))).collect();
        if actual != self.hubs { return Err(stale()); }
        let ids: Vec<_> = actual.iter().map(|h| h.structure.item_id).collect();
        let rows: BTreeMap<_, _> = dao::list(ex, &ids).await.map_err(db_err)?.into_iter().map(|r| (r.hub, r)).collect();
        let mut before = BTreeMap::new();
        let mut configurations = BTreeMap::new();
        for hub in &actual {
            let row = rows.get(&hub.structure.item_id);
            let (configuration, state) = match row {
                Some(row) => (configuration(row)?, serde_json::from_str(&row.state).map_err(db_err)?),
                None => (Configuration::Inactive, State::Inactive),
            };
            before.insert(hub.structure.item_id, (configuration.clone(), state));
            configurations.insert(hub.system.system_id, if row.is_some_and(|r| r.epoch != hub.system.ownership_epoch) || !eligible(hub) { Configuration::Inactive } else { configuration });
        }
        Ok(Locked { hubs: actual, configurations, before, persisted: rows })
    }
}
fn configuration(row: &dao::Row) -> Result<Configuration, CallError> {
    Ok(match row.mode.as_str() {
        "inactive" => Configuration::Inactive,
        "transit" => Configuration::Transit,
        "import" => Configuration::Import { sources: row.sources.clone() },
        "export" => Configuration::Export { destination: row.destination, amount: row.amount },
        _ => return Err(db_err(anyhow::anyhow!("invalid workforce mode"))),
    })
}
/// Ordered BFS includes endpoints but traverses only transit intermediates.
/// Map adjacency is already sorted and deduplicated at static-data loading.
pub(super) fn routes(sde: &infinity_sde::Sde, hubs: &[HubRow], configurations: &BTreeMap<i64, Configuration>, source: i64) -> BTreeMap<i64, Vec<i64>> {
    let Some(origin) = hubs.iter().find(|h| h.system.system_id == source && eligible(h)) else { return BTreeMap::new(); };
    let peers: BTreeMap<_, _> = hubs.iter().filter(|h| eligible(h) && h.system.alliance_id == origin.system.alliance_id).map(|h| (h.system.system_id, h)).collect();
    let mut visited = BTreeSet::from([source]);
    let mut queue = VecDeque::from([source]);
    let mut paths = BTreeMap::from([(source, vec![source])]);
    while let Some(system) = queue.pop_front() {
        for &next in sde.map.jumps(system) {
            if !visited.insert(next) || !peers.contains_key(&next) { continue; }
            let mut path = paths[&system].clone(); path.push(next); paths.insert(next, path);
            if configurations.get(&next) == Some(&Configuration::Transit) { queue.push_back(next); }
        }
    }
    paths.remove(&source);
    paths
}
impl Locked {
    pub(super) fn before_state(&self, system: i64) -> Option<&State> {
        self.hubs.iter().find(|h| h.system.system_id == system)
            .and_then(|h| self.before.get(&h.structure.item_id)).map(|(_, state)| state)
    }
    /// Reconcile after the original business rows have changed, before COMMIT.
    /// Removed/epoch-changed Hubs cannot carry configuration into a new claim.
    pub(crate) async fn reconcile<X: Send>(self, ex: &(impl Executor + ?Sized), outbox: &mut Outbox<X>, sde: &infinity_sde::Sde, definitions: &Arc<Definitions>) -> Result<(), CallError> {
        if infinity_storage::dao::lua_content::activations::latest_version(ex, crate::lua::content::sov_infrastructure::NAMESPACE).await.map_err(db_err)?.as_deref() != Some(definitions.package_version().as_str()) {
            return Err(stale());
        }
        self.reconcile_publication(ex, outbox, sde, definitions).await
    }
    /// Publication installs this generation and appends its activation atomically.
    pub(crate) async fn reconcile_publication<X: Send>(self, ex: &(impl Executor + ?Sized), outbox: &mut Outbox<X>, sde: &infinity_sde::Sde, definitions: &Arc<Definitions>) -> Result<(), CallError> {
        self.reconcile_inner(ex, outbox, sde, Some(definitions)).await
    }
    /// Without exporters, topology/configuration changes need no resource domain.
    /// A concurrent first exporter forces preparation again with real definitions.
    pub(crate) async fn reconcile_unfunded<X: Send>(self, ex: &(impl Executor + ?Sized), outbox: &mut Outbox<X>, sde: &infinity_sde::Sde) -> Result<(), CallError> {
        if self.configurations.values().any(|c| matches!(c, Configuration::Export { .. })) { return Err(stale()); }
        self.reconcile_inner(ex, outbox, sde, None).await
    }
    async fn reconcile_inner<X: Send>(mut self, ex: &(impl Executor + ?Sized), outbox: &mut Outbox<X>, sde: &infinity_sde::Sde, definitions: Option<&Arc<Definitions>>) -> Result<(), CallError> {
        let systems: BTreeSet<_> = self.hubs.iter().map(|h| h.system.system_id).collect();
        let current: Vec<_> = structures::snapshots(ex, None, None).await.map_err(db_err)?.into_iter().filter(|h| systems.contains(&h.system.system_id)).collect();
        for old in &self.hubs {
            if !current.iter().any(|h| h.structure.item_id == old.structure.item_id && h.system.ownership_epoch == old.system.ownership_epoch && eligible(h)) {
                self.configurations.insert(old.system.system_id, Configuration::Inactive);
            }
        }
        let corps: Vec<_> = current.iter().map(|h| h.owner_id).collect();
        let membership: BTreeMap<_, _> = alliances::live_corporation_alliances(ex, &corps).await.map_err(db_err)?.into_iter().map(|r| (r.corporation_id, r.alliance_id)).collect();
        let valid: Vec<_> = current.iter().filter(|h| eligible(h) && membership.get(&h.owner_id) == Some(&h.system.alliance_id)).cloned().collect();
        let mut transfers = BTreeMap::new();
        for source in &valid {
            let system = source.system.system_id;
            let Some(Configuration::Export { destination, amount }) = self.configurations.get(&system) else { continue; };
            let (_, local) = crate::services::skyhooks::queries::local_harvest(ex, system, definitions.ok_or_else(stale)?).await?;
            let reserved = local.min(*amount);
            let destination = destination.or_else(|| {
                let claimants: Vec<_> = valid.iter().filter(|h| h.system.alliance_id == source.system.alliance_id && h.system.system_id != system && matches!(self.configurations.get(&h.system.system_id), Some(Configuration::Import { sources }) if sources.contains(&system))).collect();
                (claimants.len() == 1).then(|| claimants[0].system.system_id)
            });
            let paths = routes(sde, &valid, &self.configurations, system);
            let route = destination.and_then(|dest| {
                matches!(self.configurations.get(&dest), Some(Configuration::Import { sources }) if sources.contains(&system)).then(|| paths.get(&dest).cloned()).flatten()
            });
            transfers.insert(system, (if route.is_some() { destination } else { None }, reserved, route.unwrap_or_default()));
        }
        for old in &self.hubs {
            let hub = old.structure.item_id;
            let system = old.system.system_id;
            let configuration = self.configurations.get(&system).cloned().unwrap_or(Configuration::Inactive);
            let (state, route) = match &configuration {
                Configuration::Inactive => (State::Inactive, Vec::new()),
                Configuration::Transit => (State::Transit, Vec::new()),
                Configuration::Import { sources } => (State::Import { sources: sources.iter().map(|&source| (source, transfers.get(&source).filter(|t| t.0 == Some(system)).map_or(0, |t| t.1))).collect() }, Vec::new()),
                Configuration::Export { .. } => {
                    let transfer = transfers.get(&system).cloned().unwrap_or((None, 0, Vec::new()));
                    (State::Export { destination: transfer.0, amount: transfer.1 }, transfer.2)
                }
            };
            let (before_config, before_state) = &self.before[&hub];
            if let Some(actual) = current.iter().find(|h| h.structure.item_id == hub) {
                let changed = before_config != &configuration || before_state != &state
                    || self.persisted.get(&hub).is_some_and(|r| r.epoch != actual.system.ownership_epoch || r.route != route);
                if changed {
                    let (mode, sources, destination, amount) = match &configuration {
                        Configuration::Inactive => ("inactive", Vec::new(), None, 0),
                        Configuration::Transit => ("transit", Vec::new(), None, 0),
                        Configuration::Import { sources } => ("import", sources.clone(), None, 0),
                        Configuration::Export { destination, amount } => ("export", Vec::new(), *destination, *amount),
                    };
                    dao::save(ex, &dao::Row { hub, epoch: actual.system.ownership_epoch, mode: mode.into(), sources, destination, amount, state: serde_json::to_string(&state).map_err(db_err)?, route }).await.map_err(db_err)?;
                }
            }
            if before_config != &configuration { super::notices::configured(ex, outbox, hub, system, before_config, &configuration).await?; }
            if before_state != &state { super::notices::state_changed(ex, outbox, hub, system, before_state, &state).await?; }
        }
        for before in &self.hubs {
            if let Some(after)=current.iter().find(|h|h.structure.item_id==before.structure.item_id && h.owner_id!=before.owner_id) {
                if !infinity_storage::dao::items::sov_upgrades::transfer_owner(ex,before.structure.item_id,before.owner_id,after.owner_id).await.map_err(db_err)? {
                    return Err(stale());
                }
            }
        }
        for hub in &current {
            crate::services::sov_upgrades::simulation::reconcile(ex,outbox,hub,sde,definitions).await?;
        }
        Ok(())
    }
}
/// Committed reads need no graph rebuild or content VM, even with Lua disabled.
pub(crate) async fn read(ex: &(impl Executor + ?Sized), hub: &HubRow) -> Result<(Configuration, State), CallError> {
    let rows = dao::list(ex, &[hub.structure.item_id]).await.map_err(db_err)?;
    decode(&rows, hub)
}
pub(super) fn decode(rows: &[dao::Row], hub: &HubRow) -> Result<(Configuration, State), CallError> {
    match rows.iter().find(|r| r.hub == hub.structure.item_id && r.epoch == hub.system.ownership_epoch && eligible(hub)) {
        Some(row) => Ok((configuration(row)?, serde_json::from_str(&row.state).map_err(db_err)?)),
        None => Ok((Configuration::Inactive, State::Inactive)),
    }
}
