//! Publication-ordinal daily policy selection and immutable pin verification.
//! Uses the retained activation log and normalized UTC boundaries; registry loading stays upper.
use infinity_storage::dao::lua_content::activations::ActivationRow;
use super::{policy::Policy, Error, DAILY_GOALS_NAMESPACE};

/// Select by publication ordinal; callers provide normalized UTC period boundaries.
pub fn select(rows: &[ActivationRow], start: i64, end: i64) -> Result<Option<&ActivationRow>, Error> {
    if start >= end { return Err(Error::Invalid); }
    let mut selected = None;
    let mut previous = 0;
    for (index, row) in rows.iter().enumerate() {
        if row.ordinal <= previous || row.published_at <= 0 || row.namespace != DAILY_GOALS_NAMESPACE || row.version.is_empty() || row.fingerprint.len() != 32 {
            return Err(anyhow::anyhow!("malformed daily content activation log").into());
        }
        previous = row.ordinal;
        if row.published_at < if index == 0 { end } else { start } { selected = Some(row); }
    }
    Ok(selected)
}

pub fn validate_pin(policy: &impl Policy, row: &ActivationRow) -> Result<(), Error> {
    if policy.namespace() != row.namespace || policy.version() != row.version || policy.fingerprint() != row.fingerprint.as_slice() || policy.definitions().is_none() {
        return Err(anyhow::anyhow!("retained daily content does not match its activation").into());
    }
    Ok(())
}
