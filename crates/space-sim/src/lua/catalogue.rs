//! The single in-memory catalogue of every published Lua content package and
//! its activation history, loaded once at startup in both enabled and disabled
//! modes. Disabled mode uses it for exact retained-identity validation and
//! recovery, while VM pins and script execution remain unavailable.
//! Operations only clone shared entries; the only runtime writer is the
//! publication step, which installs new packages and appended activations after
//! the publish transaction commits, before the generation swap.
use std::{collections::HashMap, sync::{Arc, Mutex, MutexGuard}};
use anyhow::Context;
use {infinity_storage::dao::lua_content::{self, activations::{self, ActivationRow}}, crate::{db::Db}}; use infinity_service::call::{db_err, CallError};
use infinity_sde::Sde;
use infinity_config::lua::LuaConfig;
use super::{content::{self, adaption::Definitions, CanonicalPackage, CanonicalPackages, Package, PinnedPolicy}, registry::Registry, reload::{HostUnavailable, MissingRetainedPackage}};

/// One authenticated package row, VM-free mechanical projections and the enabled
/// VM pin. Publication replaces mechanical handles with the pin's canonical Arcs.
struct Entry {
    row: Arc<content::pack::PackageData>,
    adaption: Option<Arc<Definitions>>,
    sov_resources: Option<Arc<content::sov_infrastructure::Definitions>>,
    skyhooks: Option<Arc<content::skyhooks::Policy>>,
    sov_upgrades: Option<Arc<content::sov_upgrades::Definitions>>,
    mercenary_dens: Option<Arc<content::mercenary_dens::Policy>>,
    mercenary_activities: Option<Arc<content::mercenary_activities::Policy>>,
    abyssal: Option<Arc<content::abyssal::model::CompiledAbyssContent>>,
    policy: Option<PinnedPolicy>,
}

#[derive(Default)]
struct NamespaceEntry {
    /// Retained packages by version; entries are never removed or mutated.
    packages: HashMap<String, Entry>,
    /// Append-only durable activation order, copy-on-write replaced on publish.
    history: Arc<Vec<ActivationRow>>,
}

pub(crate) struct Catalogue {
    namespaces: Mutex<HashMap<String, NamespaceEntry>>,
}

fn missing(namespace: &str, version: &str) -> CallError {
    CallError::Internal(MissingRetainedPackage { namespace: namespace.to_owned(), version: version.to_owned() }.into())
}

impl Catalogue {
    /// Reads both content tables exactly once. Every stored package is kept,
    /// including versions no current script registers; an invalid package or
    /// activation reference fails startup with the precise identity.
    pub(crate) async fn load(db: &Db, config: &LuaConfig, _sde: &Sde) -> anyhow::Result<Arc<Self>> {
        let packages = lua_content::load_all(db).await?;
        let activations = activations::load_all(db).await?;
        let mut namespaces: HashMap<String, NamespaceEntry> = HashMap::new();
        for row in packages {
            let identity = format!("{}/{}", row.namespace, row.version);
            let row = content::pack::load(config, &row)?;
            let adaption = if row.namespace == "ship_adaption" {
                Some(Arc::new(content::decode_retained_adaption(&row, config)
                    .with_context(|| format!("retained adaptation package {identity}"))?))
            } else {
                None
            };
            let sov_resources = if row.namespace == content::sov_infrastructure::NAMESPACE { Some(Arc::new(content::sov_infrastructure::decode_retained(&row, config)?)) } else { None };
            let skyhooks = if row.namespace == content::skyhooks::NAMESPACE { Some(Arc::new(content::skyhooks::decode_retained(&row, config)?)) } else { None };
            if row.namespace == content::workforce::NAMESPACE { content::workforce::decode_retained(&row, config)?; }
            let sov_upgrades = if row.namespace == content::sov_upgrades::NAMESPACE { Some(Arc::new(content::sov_upgrades::decode_retained(&row, config)?)) } else { None };
            let mercenary_dens = if row.namespace == content::mercenary_dens::NAMESPACE { Some(Arc::new(content::mercenary_dens::decode_retained(&row, config)?)) } else { None };
            let mercenary_activities = if row.namespace == content::mercenary_activities::NAMESPACE { Some(Arc::new(content::mercenary_activities::decode_retained(&row, config)?)) } else { None };
            let abyssal = if row.namespace == content::abyssal::NAMESPACE {
                content::verify_row(&row, config.data_file_limit_bytes)?;
                Some(Arc::new(serde_json::from_slice(&row.data).with_context(|| format!("retained Abyss package {identity}"))?))
            } else { None };
            namespaces.entry(row.namespace.clone()).or_default()
                .packages.insert(row.version.clone(), Entry { row: Arc::new(row), adaption, sov_resources, skyhooks, sov_upgrades, mercenary_dens, mercenary_activities, abyssal, policy: None });
        }
        let mut groups: HashMap<String, Vec<ActivationRow>> = HashMap::new();
        for row in activations {
            groups.entry(row.namespace.clone()).or_default().push(row);
        }
        for (namespace, mut rows) in groups {
            rows.sort_by_key(|row| row.ordinal);
            let entry = namespaces.entry(namespace.to_owned()).or_default();
            let mut previous = 0;
            for row in rows {
                let package = entry.packages.get(&row.version)
                    .with_context(|| format!("retained activation {} references unknown package {}/{}", row.ordinal, namespace, row.version))?;
                anyhow::ensure!(row.ordinal > previous && row.published_at > 0 && row.fingerprint == package.row.fingerprint,
                    "invalid retained activation {} for {}/{}", row.ordinal, namespace, row.version);
                previous = row.ordinal;
                Arc::make_mut(&mut entry.history).push(row);
            }
        }
        Ok(Arc::new(Self { namespaces: Mutex::new(namespaces) }))
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<String, NamespaceEntry>> {
        infinity_core::poison::lock_or_exit(self.namespaces.lock())
    }
    /// Check one retained package identity without cloning or decoding it.
    pub(super) fn validate_identity(&self, namespace: &str, version: &str) -> Result<(), CallError> {
        let namespaces = self.lock();
        namespaces.get(namespace).and_then(|group| group.packages.get(version))
            .map(|_| ())
            .ok_or_else(|| missing(namespace, version))
    }


    /// The VM-free adaptation definitions built at load; zero SQL, zero decode.
    pub(crate) fn adaption(&self, namespace: &str, version: &str) -> Result<Arc<Definitions>, CallError> {
        let namespaces = self.lock();
        let entry = namespaces.get(namespace).and_then(|group| group.packages.get(version))
            .ok_or_else(|| missing(namespace, version))?;
        entry.adaption.clone()
            .ok_or_else(|| db_err(anyhow::anyhow!("retained package {namespace}/{version} is not adaptation content")))
    }

    /// Exact retained identity, or the final durable activation when disabled.
    /// No VM execution, disk fallback or selection from a skyhook row is involved.
    pub(crate) fn sov_resources(&self, version: Option<&str>) -> Result<Arc<content::sov_infrastructure::Definitions>, CallError> {
        let namespaces = self.lock();
        let group = namespaces.get(content::sov_infrastructure::NAMESPACE).ok_or_else(|| CallError::Internal(HostUnavailable.into()))?;
        let version = version.or_else(|| group.history.last().map(|row| row.version.as_str())).ok_or_else(|| CallError::Internal(HostUnavailable.into()))?;
        group.packages.get(version).and_then(|entry| entry.sov_resources.clone()).ok_or_else(|| missing(content::sov_infrastructure::NAMESPACE, version))
    }
    pub(crate) fn skyhooks(&self, version: Option<&str>) -> Result<Arc<content::skyhooks::Policy>, CallError> {
        let namespaces = self.lock();
        let group = namespaces.get(content::skyhooks::NAMESPACE).ok_or_else(|| CallError::Internal(HostUnavailable.into()))?;
        let version = version.or_else(|| group.history.last().map(|row| row.version.as_str())).ok_or_else(|| CallError::Internal(HostUnavailable.into()))?;
        group.packages.get(version).and_then(|entry| entry.skyhooks.clone()).ok_or_else(|| missing(content::skyhooks::NAMESPACE, version))
    }
    pub(crate) fn sov_upgrades(&self, version: Option<&str>) -> Result<Arc<content::sov_upgrades::Definitions>, CallError> {
        let namespaces = self.lock();
        let group = namespaces.get(content::sov_upgrades::NAMESPACE).ok_or_else(|| CallError::Internal(HostUnavailable.into()))?;
        let version = version.or_else(|| group.history.last().map(|row| row.version.as_str())).ok_or_else(|| CallError::Internal(HostUnavailable.into()))?;
        group.packages.get(version).and_then(|entry| entry.sov_upgrades.clone()).ok_or_else(|| missing(content::sov_upgrades::NAMESPACE, version))
    }
    pub(crate) fn mercenary_dens(&self, version: Option<&str>) -> Result<Arc<content::mercenary_dens::Policy>, CallError> {
        let namespaces = self.lock();
        let group = namespaces.get(content::mercenary_dens::NAMESPACE).ok_or_else(|| CallError::Internal(HostUnavailable.into()))?;
        let version = version.or_else(|| group.history.last().map(|row| row.version.as_str())).ok_or_else(|| CallError::Internal(HostUnavailable.into()))?;
        group.packages.get(version).and_then(|entry| entry.mercenary_dens.clone()).ok_or_else(|| missing(content::mercenary_dens::NAMESPACE, version))
    }
    pub(crate) fn mercenary_activities(&self, version: Option<&str>) -> Result<Arc<content::mercenary_activities::Policy>, CallError> {
        let namespaces = self.lock();
        let group = namespaces.get(content::mercenary_activities::NAMESPACE).ok_or_else(|| CallError::Internal(HostUnavailable.into()))?;
        let version = version.or_else(|| group.history.last().map(|row| row.version.as_str())).ok_or_else(|| CallError::Internal(HostUnavailable.into()))?;
        group.packages.get(version).and_then(|entry| entry.mercenary_activities.clone()).ok_or_else(|| missing(content::mercenary_activities::NAMESPACE, version))
    }
    pub(crate) fn abyssal(&self, version: &str, digest: &str) -> Result<Arc<content::abyssal::model::CompiledAbyssContent>, CallError> {
        let namespaces = self.lock();
        let group = namespaces.get(content::abyssal::NAMESPACE).ok_or_else(|| CallError::Internal(HostUnavailable.into()))?;
        let entry = group.packages.get(version).ok_or_else(|| missing(content::abyssal::NAMESPACE, version))?;
        if infinity_core::hash::sha256_hex(&entry.row.fingerprint) != digest {
            return Err(missing(content::abyssal::NAMESPACE, version));
        }
        entry.abyssal.clone().ok_or_else(|| missing(content::abyssal::NAMESPACE, version))
    }

    /// The VM-layer pin of a retained package; unavailable until the enabled
    /// host completes the pin layer, and never a database fallback.
    pub(super) fn resolve(&self, namespace: &str, version: &str) -> Result<PinnedPolicy, CallError> {
        let namespaces = self.lock();
        let entry = namespaces.get(namespace).and_then(|group| group.packages.get(version))
            .ok_or_else(|| missing(namespace, version))?;
        entry.policy.clone().ok_or_else(|| CallError::Internal(HostUnavailable.into()))
    }

    /// Immutable activation history snapshot for one namespace; empty for a
    /// namespace that never published.
    pub(super) fn activations(&self, namespace: &str) -> Arc<Vec<ActivationRow>> {
        self.lock().get(namespace).map(|entry| entry.history.clone()).unwrap_or_default()
    }

    /// Head ordinal of one namespace history; the namespace version used for
    /// publication-stability checks.
    pub(super) fn head(&self, namespace: &str) -> Option<i64> {
        self.lock().get(namespace).and_then(|entry| entry.history.last().map(|row| row.ordinal))
    }

    /// Snapshot of every stored package identity for a generation build:
    /// the shared row, the decoded adaptation definitions and the pinned
    /// built package keyed by (namespace, version). Capturing a flat map
    /// keeps no catalogue back-reference.
    pub(super) fn canonical(&self) -> Arc<CanonicalPackages> {
        Arc::new(self.lock().iter()
            .flat_map(|(namespace, group)| group.packages.iter()
                .map(|(version, entry)| ((namespace.clone(), version.clone()), CanonicalPackage {
                    row: entry.row.clone(),
                    package: entry.policy.as_ref().map(|policy| policy.package().clone()),
                    adaption: entry.adaption.clone(),
                })))
            .collect())
    }

    /// Entries still missing the VM-layer pin; the enabled host builds them
    /// once during startup.
    pub(super) fn unpinned(&self) -> Vec<(String, String, Arc<content::pack::PackageData>, Option<Arc<Definitions>>)> {
        self.lock().iter()
            .flat_map(|(namespace, group)| group.packages.iter()
                .filter(|(_, entry)| entry.policy.is_none())
                .map(|(version, entry)| (namespace.clone(), version.clone(), entry.row.clone(), entry.adaption.clone())))
            .collect()
    }

    /// Installs committed publication work in one short critical section:
    /// appended activation rows, the new generation's current packages and the
    /// prepared retained pins, then rebinds every retained pin to the new
    /// registry so no superseded claims VM stays referenced. Runs only after
    /// the publish transaction commits and before the generation swap.
    pub(super) fn install(&self, registry: &Arc<Registry>, current: Vec<Arc<Package>>, appended: Vec<ActivationRow>, prepared: Vec<PinnedPolicy>) -> anyhow::Result<()> {
        let mut namespaces = infinity_core::poison::lock_or_exit(self.namespaces.lock());
        for row in appended {
            let entry = namespaces.entry(row.namespace.clone()).or_default();
            anyhow::ensure!(entry.history.last().is_none_or(|last| row.ordinal > last.ordinal),
                "retained activation ordinal out of order for {}", row.namespace);
            Arc::make_mut(&mut entry.history).push(row);
        }
        for package in current {
            let pin = PinnedPolicy::pin_retained(registry.clone(), package.clone());
            namespaces.entry(package.namespace().to_owned()).or_default()
                .packages.insert(package.version().to_owned(), Entry {
                    row: package.row.clone(),
                    adaption: package.adaption().cloned(),
                    sov_resources: pin.sov_infrastructure().cloned(),
                    skyhooks: pin.skyhooks().cloned(),
                    sov_upgrades: pin.sov_upgrades().cloned(),
                    mercenary_dens: pin.mercenary_dens().cloned(),
                    mercenary_activities: pin.mercenary_activities().cloned(),
                    abyssal: pin.abyssal().cloned(),
                    policy: Some(pin),
                });
        }
        for policy in prepared {
            let entry = namespaces.get_mut(policy.namespace())
                .and_then(|group| group.packages.get_mut(policy.version()))
                .ok_or_else(|| anyhow::anyhow!("retained authored policy {}/{} not found", policy.namespace(), policy.version()))?;
            entry.sov_resources = policy.sov_infrastructure().cloned();
            entry.skyhooks = policy.skyhooks().cloned();
            entry.sov_upgrades = policy.sov_upgrades().cloned();
            entry.mercenary_dens = policy.mercenary_dens().cloned();
            entry.mercenary_activities = policy.mercenary_activities().cloned();
            entry.abyssal = policy.abyssal().cloned();
            entry.policy = Some(policy);
        }
        for namespace in namespaces.values_mut() {
            for entry in namespace.packages.values_mut() {
                if let Some(policy) = &entry.policy {
                    if !policy.pinned_on(registry) {
                        entry.policy = Some(PinnedPolicy::pin_retained(registry.clone(), policy.package().clone()));
                    }
                }
            }
        }
        Ok(())
    }
}
