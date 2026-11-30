//! Generation-pinned organization rules. Content is compiled at reload, never
//! evaluated while a membership or wallet transaction holds database locks.
use crate::{lua}; use infinity_service::call::{db_err, CallError};

pub(crate) fn prepare() -> Result<lua::content::PinnedPolicy, CallError> {
    let pin = lua::content_policy("alliance_governance")?;
    let admission = lua::admit_content(&pin)?;
    Ok(admission.policy().clone())
}

pub(crate) fn rules(pin: &lua::content::PinnedPolicy) -> Result<&infinity_social::alliances::policy::Policy, CallError> {
    pin.alliance_governance().map(|policy| policy.as_ref())
        .ok_or_else(|| db_err(anyhow::anyhow!("invalid organization policy domain")))
}
