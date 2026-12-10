//! Authored capital decisions and guarded persistence for sovereignty transitions.
//! Callers prepare outside locks, lock policy before systems and revalidate the
//! complete alliance-owned set. Durable scheduling is shared by RPC and lifecycle.
use {infinity_storage::{dao::sovereignty::{policy::{self, PolicyRow}, systems::SystemRow}, Executor}, crate::lua::content::{PinnedPolicy, PolicyPlan}}; use infinity_service::call::{db_err, CallError};
pub(crate) mod council;


/// `owned` includes the planned unique claim for initialization.
pub(crate) fn prepare_initial(pin: &PinnedPolicy, expected: &PolicyRow, owned: &[SystemRow], system: i64, now: i64) -> Result<PolicyPlan, CallError> {
    pin.council("ownership", expected, owned, Some(system), None, now).map(PolicyPlan::Council)
}

pub(crate) fn prepare_loss(pin: &PinnedPolicy, expected: &PolicyRow, owned: &[SystemRow], system: i64, now: i64) -> Result<PolicyPlan, CallError> {
    let remaining: Vec<_> = owned.iter().filter(|row| row.system_id != system).cloned().collect();
    pin.council("ownership", expected, &remaining, None, None, now).map(PolicyPlan::Council)
}

/// The caller holds the policy lock and revalidated all system dependencies.
pub(crate) async fn apply(ex: &(impl Executor + ?Sized), expected: &PolicyRow, plan: &PolicyPlan, now: i64) -> Result<PolicyRow, CallError> {
    let mut row = match plan {
        PolicyPlan::Unchanged => return Ok(expected.clone()),
        PolicyPlan::Council(next) => next.clone(),
        PolicyPlan::Capital { current_system, not_before } => {
            let mut row = expected.clone();
            row.current_capital_system = Some(*current_system);
            row.last_capital_changed_at = Some(now);
            row.capital_change_not_before = Some(*not_before);
            row
        }
        PolicyPlan::CapitalLost { not_before } => {
            let mut row = expected.clone();
            row.current_capital_system = None;
            row.capital_lost_at = Some(now);
            row.capital_change_not_before = Some(*not_before);
            row
        }
        PolicyPlan::SelfDestruct { .. } => return Err(db_err(anyhow::anyhow!("invalid capital plan"))),
    };
    if row == *expected { return Ok(row); }
    if !policy::replace(ex, expected.revision, &row).await.map_err(db_err)? {
        return Err(db_err(anyhow::anyhow!("stale capital policy")));
    }
    row.revision += 1;
    super::jobs::schedule_policy(ex, &row).await?;
    super::windows::schedule(ex, &row, now).await?;
    Ok(row)
}
