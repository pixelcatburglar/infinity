//! Atomic generation replacement. The old VM remains reachable by every call
//! that obtained its registry before the swap; failed builds leave it untouched.
//! The shared startup catalogue holds every published package and activation;
//! a real development-index activation change notifies the indices scheduler
//! only after the new generation is published.

use std::sync::{Arc, Mutex};
use tokio::sync::watch;
use infinity_storage::dao::lua_content::activations::ActivationRow;
use infinity_config::lua::LuaConfig;
use super::{catalogue::Catalogue, host::Resources, registry::Registry, vm};

/// A referenced retained package is absent from `game.lua_content_versions`.
/// Corrupt hashes, schema or compiler identities are distinct errors, never this.
#[derive(Debug)]
pub(crate) struct MissingRetainedPackage {
    pub namespace: String,
    pub version: String,
}
impl std::fmt::Display for MissingRetainedPackage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "retained authored policy {}/{} not found", self.namespace, self.version)
    }
}
impl std::error::Error for MissingRetainedPackage {}

/// No usable Lua host exists to reopen retained packages.
#[derive(Debug)]
pub struct HostUnavailable;
impl std::fmt::Display for HostUnavailable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.write_str("Lua host is unavailable") }
}
impl std::error::Error for HostUnavailable {}

pub struct Host {
    pub config: LuaConfig,
    pub resources: Resources,
    catalogue: Arc<Catalogue>,
    current: watch::Sender<Arc<Registry>>,
    reload: Arc<tokio::sync::Mutex<()>>,
    publication: Mutex<()>,
}

impl Host {
    /// Builds the current generation against the shared startup catalogue and
    /// prepares the retained pin layer for every stored package before this
    /// host becomes usable. Current packages are pinned from the generation
    /// build itself and never recompiled; a failed historical build aborts
    /// before the publish transaction, never after it.
    pub(crate) async fn new(config: LuaConfig, resources: Resources, catalogue: Arc<Catalogue>) -> anyhow::Result<Self> {
        let registry = Arc::new(vm::build(&config, &resources, &catalogue)?);
        let mut prepared = Vec::new();
        for (namespace, version, row, adaption) in catalogue.unpinned() {
            if registry.content.packages.get(&namespace).is_some_and(|package| package.version() == version && package.row == row) {
                continue;
            }
            prepared.push(super::content::PinnedPolicy::reopen(registry.clone(), row, adaption, &config, &resources.sde).map_err(|error| anyhow::anyhow!("{error:?}"))?);
        }
        let appended = publish(&resources, &registry, &catalogue, &prepared, &config, infinity_core::time::filetime_now()).await?;
        catalogue.install(&registry, registry.content.packages.values().cloned().collect(), appended, prepared)?;
        let (current, _) = watch::channel(registry);
        Ok(Self { config, resources, catalogue, current, reload: Arc::new(tokio::sync::Mutex::new(())), publication: Mutex::new(()) })
    }

    pub fn snapshot(&self) -> Arc<Registry> {
        self.current.borrow().clone()
    }

    pub fn subscribe(&self) -> watch::Receiver<Arc<Registry>> {
        self.current.subscribe()
    }

    pub(crate) fn catalogue(&self) -> &Arc<Catalogue> {
        &self.catalogue
    }

    /// Retained-policy handle for prepared consumers and this host's own
    /// publication notification: the same catalogue plus the reload guard.
    pub(crate) fn policies(&self) -> super::RetainedPolicies {
        super::RetainedPolicies { catalogue: self.catalogue.clone(), reload: self.reload.clone() }
    }

    pub(crate) fn admit(&self, policy: &super::content::PinnedPolicy) -> Result<super::content::OwnedAdmission, super::content::AdmissionError> {
        let _gate = infinity_core::poison::lock_or_exit(self.publication.lock());
        policy.admit(&self.snapshot())
    }

    pub async fn reload(&self) -> anyhow::Result<()> {
        self.publish_at(infinity_core::time::filetime_now()).await
    }

    /// The one publication path: build the candidate, run the publish
    /// transaction, install the committed packages and activations into the
    /// shared catalogue, then swap the generation. A failure before COMMIT
    /// leaves the old generation and catalogue untouched.
    async fn publish_at(&self, published_at: i64) -> anyhow::Result<()> {
        let _guard = self.reload.lock().await;
        let candidate = Arc::new(vm::build(&self.config, &self.resources, &self.catalogue)?);
        super::content::check_compatible(&self.snapshot().content, &candidate.content)?;
        let appended = publish(&self.resources, &candidate, &self.catalogue, &[], &self.config, published_at).await?;
        let mut changed: Vec<String> = appended.iter().map(|row| row.namespace.clone()).collect();
        changed.sort();
        changed.dedup();
        {
            let _gate = infinity_core::poison::lock_or_exit(self.publication.lock());
            self.catalogue.install(&candidate, candidate.content.packages.values().cloned().collect(), appended, Vec::new())?;
            self.current.send_replace(candidate);
        }
        if changed.iter().any(|namespace| namespace == super::content::indices::NAMESPACE) {
            // The activation is already committed; a failed notification never
            // means the reload kept the old generation.
            if let Err(error) = crate::services::sovereignty::indices::jobs::policy_published(&self.resources.db, &self.resources.world, &self.policies()).await {
                tracing::warn!(target: "infinity_server::lua::reload", "development-index policy publication notification failed: {error:#?}");
            }
        }
        Ok(())
    }
}

/// Persists the generation's packages inside one publication transaction and
/// returns exactly the activation rows that were appended. The catalogue is
/// updated by the caller only after COMMIT.
async fn publish(resources: &Resources, registry: &Arc<Registry>, catalogue: &Catalogue, retained: &[super::content::PinnedPolicy], config: &LuaConfig, published_at: i64) -> anyhow::Result<Vec<ActivationRow>> {
    for package in registry.content.packages.values() {
        super::content::pack::persist(config, &package.row)?;
    }
    let mut rows: Vec<_> = registry.content.packages.values().map(|package| package.row.identity.clone()).collect();
    if rows.is_empty() { return Ok(Vec::new()); }
    rows.sort_by(|a: &infinity_storage::dao::lua_content::PackageRow, b: &infinity_storage::dao::lua_content::PackageRow| (&a.namespace, &a.version).cmp(&(&b.namespace, &b.version)));
    // Reopen/resolve old immutable packages before entering the transaction.
    // Startup passes its prepared pin layer because the host is not installed yet.
    let current = registry.content.packages.get(super::content::sov_infrastructure::NAMESPACE)
        .map(|_| super::content::PinnedPolicy::pin(registry.clone(), super::content::sov_infrastructure::NAMESPACE)).transpose()
        .map_err(|error| anyhow::anyhow!("{error:?}"))?;
    let preparation = if let Some(current) = current.as_ref() {
        let definitions = current.sov_infrastructure().ok_or_else(|| anyhow::anyhow!("invalid resource package"))?;
        Some(crate::services::skyhooks::production::prepare_all(&resources.db, definitions, &|version| {
            if version == current.version() { return Ok(definitions.clone()); }
            let policy = retained.iter().find(|policy| policy.namespace() == super::content::sov_infrastructure::NAMESPACE && policy.version() == version).cloned()
                .map(Ok).unwrap_or_else(|| catalogue.resolve(super::content::sov_infrastructure::NAMESPACE, version))?;
            policy.sov_infrastructure().cloned().ok_or_else(|| infinity_service::call::db_err(anyhow::anyhow!("invalid retained resource package")))
        }).await.map(Arc::new).map_err(|error| anyhow::anyhow!("{error:?}"))?)
    } else { None };
    let den = registry.content.packages.get(super::content::mercenary_dens::NAMESPACE)
        .map(|_| super::content::PinnedPolicy::pin(registry.clone(), super::content::mercenary_dens::NAMESPACE)).transpose()
        .map_err(|error| anyhow::anyhow!("{error:?}"))?;
    let den_preparation = if let Some(den) = den {
        let definitions = den.mercenary_dens().ok_or_else(|| anyhow::anyhow!("invalid mercenary-den package"))?;
        let resource_definitions = current.as_ref().and_then(|pin| pin.sov_infrastructure())
            .ok_or_else(|| anyhow::anyhow!("mercenary-den publication requires resource definitions"))?;
        Some(crate::services::mercenary_dens::production::prepare_all_with_resources(&resources.db, definitions, &|version| {
            if version == den.version() { return Ok(definitions.clone()); }
            let policy = retained.iter().find(|policy| policy.namespace() == super::content::mercenary_dens::NAMESPACE && policy.version() == version).cloned()
                .map(Ok).unwrap_or_else(|| catalogue.resolve(super::content::mercenary_dens::NAMESPACE, version))?;
            policy.mercenary_dens().cloned().ok_or_else(|| infinity_service::call::db_err(anyhow::anyhow!("invalid retained mercenary-den package")))
        }, resource_definitions).await.map(Arc::new).map_err(|error| anyhow::anyhow!("{error:?}"))?)
    } else { None };
    resources.db.transaction(|tx, outbox: &mut crate::db::outbox::Outbox| {
        let rows = rows.clone();
        let preparation = preparation.clone();
        let den_preparation = den_preparation.clone();
        let sde = resources.sde.clone();
        Box::pin(async move {
            // Fence all namespaces before organization, system or domain locks.
            // Rows are already sorted by (namespace, version).
            let mut previous_namespace: Option<&str> = None;
            for row in &rows {
                if previous_namespace != Some(row.namespace.as_str()) {
                    infinity_storage::dao::lua_content::activations::lock_namespace(tx, &row.namespace, true).await
                        .map_err(infinity_service::call::db_err)?;
                    previous_namespace = Some(row.namespace.as_str());
                }
            }
            if let Some(den) = den_preparation.as_ref() {
                let network = crate::services::workforce::network::Prepared::merge(
                    std::iter::once(den.network().clone()).chain(preparation.as_ref().map(|plan| plan.network().clone())));
                if !network.admit(tx, &[], &[], &[]).await? { return Err(crate::services::sovereignty::stale_error()); }
                let locked = network.prelock(tx).await?;
                if let Some(preparation) = preparation.as_ref() {
                    crate::services::skyhooks::production::apply_all(tx, outbox, preparation, published_at).await?;
                    crate::services::mercenary_dens::production::apply_all(tx, outbox, den, published_at).await?;
                    crate::services::skyhooks::production::reconcile_locked(tx, outbox, preparation, locked, &sde).await?;
                } else {
                    crate::services::mercenary_dens::production::apply_all_locked(tx, outbox, den, published_at, locked, &sde).await?;
                }
            } else if let Some(preparation) = preparation.as_ref() {
                let locked = preparation.prelock(tx).await?;
                crate::services::skyhooks::production::apply_all_locked(tx, outbox, preparation, published_at, locked, &sde).await?;
            }
            infinity_storage::dao::lua_content::activations::publish(tx, &rows, published_at).await.map_err(infinity_service::call::db_err)
        })
    }, |appended, outbox| async move { crate::db::outbox::dispatch_world(appended, outbox, &resources.world) }).await
    .map_err(|error| match error { infinity_service::call::CallError::Internal(error) => error, error => anyhow::anyhow!("{error:?}") })
}


#[cfg(all(test, any(feature = "tests-lua", feature = "tests-content", feature = "tests-gateway")))]
pub(crate) mod tests;
