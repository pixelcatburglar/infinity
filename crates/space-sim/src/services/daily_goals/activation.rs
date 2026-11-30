//! Period-scoped daily content selection from the retained publication history.
//! The client daily periods use UTC boundaries supplied by the period DAO.
//! Retained content is not a gateway admission; pins live only for one operation.
use std::{collections::HashMap, sync::Arc};
use {infinity_storage::dao::lua_content::activations::ActivationRow, crate::lua::content::PinnedPolicy};
use super::{Error, Resources, DAILY_GOALS_NAMESPACE};
use infinity_social::daily_goals::activation::{select, validate_pin};

/// An operation-scoped snapshot of the retained activation history.
pub(crate) struct ActivationHistory { rows: Arc<Vec<ActivationRow>>, pins: HashMap<String, PinnedPolicy> }

pub(crate) fn load(resources: &Resources) -> ActivationHistory {
    ActivationHistory { rows: resources.policies.activations(DAILY_GOALS_NAMESPACE), pins: HashMap::new() }
}


/// Proof that this exact retained package was selected for one period.
pub(crate) struct PeriodPolicy { kind: String, start: i64, end: i64, policy: PinnedPolicy }
impl PeriodPolicy {
    pub(crate) fn kind(&self) -> &str { &self.kind }
    pub(crate) fn start(&self) -> i64 { self.start }
    pub(crate) fn end(&self) -> i64 { self.end }
    pub(crate) fn policy(&self) -> &PinnedPolicy { &self.policy }
}

pub(crate) fn resolve(resources: &Resources, history: &mut ActivationHistory, kind: &str, start: i64, end: i64) -> Result<Option<PeriodPolicy>, Error> {
    if kind != "day" && kind != "month" { return Err(Error::Invalid); }
    let Some(row) = select(history.rows.as_slice(), start, end)? else { return Ok(None); };
    let (policy, newly_resolved) = match history.pins.get(&row.version) {
        Some(policy) => (policy.clone(), false),
        None => (resources.policies.resolve(DAILY_GOALS_NAMESPACE, &row.version).map_err(Error::from)?, true),
    };
    validate_pin(&policy, row)?;
    if newly_resolved { history.pins.insert(row.version.clone(), policy.clone()); }
    Ok(Some(PeriodPolicy { kind: kind.to_owned(), start, end, policy }))
}

#[cfg(all(test, feature = "tests-content"))] mod tests;
