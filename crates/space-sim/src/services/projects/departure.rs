//! Prepared earned-right settlement at the authorized corporation departure boundary.
//! Canonical corpRegistry leave/kick/dissolve supplies its own law hold and authority.
//! Source flush and retained-policy preparation happen outside all economic and
//! database locks; payment and membership writes share the same transaction.
use std::collections::{BTreeMap, BTreeSet};
use infinity_storage::dao::projects;
use crate::db::{Transaction, outbox::Outbox};
use super::{Error, Resources, progress::batch::Batch, rewards, notices, terminal};

pub(crate) struct Prepared {
    batch: Batch,
    corporation: i64,
    cohort: Vec<i64>,
    earned: BTreeMap<i64, Vec<String>>,
    ids: Vec<String>,
}
impl Prepared {
    /// Flush and freeze source, rights and policies before every market/law lock.
    pub(crate) async fn prepare(resources: &Resources, corporation: i64, cohort: &[i64]) -> Result<Self, Error> {
        let mut ids = BTreeSet::new();
        let mut earned = BTreeMap::new();
        let mut cohort = cohort.to_vec(); cohort.sort_unstable(); cohort.dedup();
        for &character in &cohort {
            let rights = projects::participants::unpaid_project_ids(&resources.db, character).await?;
            for id in &rights {
                let row = projects::instances::get(&resources.db, id).await?.ok_or(Error::Unavailable)?;
                resources.policies.resolve(&row.namespace, &row.version)?;
                ids.insert(id.clone());
            }
            earned.insert(character, rights);
        }
        let batch = Batch::prepare_with_extra(resources, corporation, &ids.iter().cloned().collect::<Vec<_>>()).await?;
        ids.extend(batch.ids().cloned());
        Ok(Self { batch, corporation, cohort, earned, ids: ids.into_iter().collect() })
    }
    pub(crate) async fn prelock(&self, tx: &Transaction<'_>, characters: &[i64]) -> Result<(), Error> {
        self.batch.prelock(tx, &self.ids, characters).await?;
        for (&character, expected) in &self.earned {
            if projects::participants::unpaid_project_ids(tx, character).await? != *expected { return Err(Error::Conflict); }
        }
        Ok(())
    }
    /// Invoked by infinity-social only after the exact exit authorization succeeds.
    pub(crate) async fn settle(&self, tx: &Transaction<'_>, outbox: &mut Outbox, resources: &Resources, dissolve: Option<(i64, i64)>) -> Result<(), Error> {
        self.batch.apply(tx, outbox, resources).await?;
        for &character in &self.cohort {
            let ids = projects::participants::unpaid_project_ids(tx, character).await?;
            if ids.iter().any(|id| self.ids.binary_search(id).is_err()) { return Err(Error::Conflict); }
            rewards::settle_departure_in(tx, outbox, &ids, character).await?;
        }
        if let Some((closer, at)) = dissolve {
            for id in self.batch.ids() {
                let row = projects::instances::get(tx, id).await?.ok_or(Error::Unavailable)?;
                if row.status != "active" || row.corporation_id != self.corporation { continue; }
                let status = if row.progress == row.target { "completed" } else { "closed" };
                if !projects::instances::finish(tx, id, row.revision, status, at).await? { return Err(Error::Conflict); }
                if status == "closed" { notices::closed_dissolving(tx, outbox, &row, closer).await?; }
                rewards::refund_in(tx, outbox, id).await?;
                crate::scheduler::cancel(tx, &format!("{}:{id}", terminal::EXPIRY_KIND)).await?;
                crate::scheduler::cancel(tx, &format!("{}:{id}", terminal::FINALIZE)).await?;
            }
        }
        Ok(())
    }
}
