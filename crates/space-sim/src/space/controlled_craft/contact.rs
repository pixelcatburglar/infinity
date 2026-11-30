//! Exclusive contact claims.
//!
//! A claim stores the token the domain presented when it admitted the
//! contact. Losing control does not clear it. `release_contact` clears only
//! the claim whose token still matches, so an old release cannot drop a
//! claim taken under a later order.

use super::control::ControlRecord;
use crate::space::System;

/// The domain token that currently owns the contact.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ContactClaim {
    pub token: u64,
}

impl System {
    /// Record `token` as the owner of this craft's contact.
    ///
    /// A second claim is refused while one is held. The caller has already
    /// applied its own distance, cargo and order gates.
    pub(crate) fn claim_contact(&mut self, id: i64, token: u64) -> bool {
        if !self.contains(id) || self.controlled_craft.get(&id).is_none_or(|record| record.contact.is_some()) { return false; }
        let Some(record) = self.controlled_craft.get_mut(&id) else { return false };
        record.contact = Some(ContactClaim { token });
        true
    }

    /// Whether this craft still holds the contact claimed with `token`.
    pub(crate) fn owns_contact(&self, id: i64, token: u64) -> bool {
        self.controlled_craft.get(&id).is_some_and(|record| record.contact == Some(ContactClaim { token }))
            && self.contains(id)
    }

    /// Release only the claim stored under `token`. A newer claim stays.
    pub(crate) fn release_contact(&mut self, id: i64, token: u64) -> bool {
        let Some(record) = self.controlled_craft.get_mut(&id).filter(|record| record.contact == Some(ContactClaim { token })) else { return false };
        record.contact = None;
        true
    }
}

impl ControlRecord {
    pub(in crate::space) fn contact_token(&self) -> Option<u64> {
        self.contact.map(|claim| claim.token)
    }
}
