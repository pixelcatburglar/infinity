//! Control identity and the publication fence.
//!
//! `bind_control`, `lose_control` and `remove_control` are the only writers.
//! A snapshot is a scalar copy for one turn or one await; writing it back is
//! not an authority. The fence pairs the persistent item membership with the
//! control epoch so a replaced ball or a new controller cannot match an old
//! publication.

use super::contact::ContactClaim;
use crate::space::System;
use infinity_core::consts::OWNER_UNOWNED;

/// Controller item, controlling character and control epoch for one craft.
/// The owner is read from the live ball at the same item id.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ControlRecord {
    pub controller: Option<i64>,
    pub controller_owner: Option<i64>,
    pub control_epoch: u64,
    pub(super) contact: Option<ContactClaim>,
}

/// Immutable scalars copied out of one actor turn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ControlSnapshot {
    pub owner: i64,
    pub controller: Option<i64>,
    pub controller_owner: Option<i64>,
    pub control_epoch: u64,
    pub membership: u64,
}

impl System {

    /// The live ball owner, or nothing when the ball is gone or unowned.
    pub(crate) fn craft_owner(&self, id: i64) -> Option<i64> {
        self.ball(id).map(|ball| ball.owner_id).filter(|&owner| owner != OWNER_UNOWNED)
    }

    /// Copy the current identity. The copy cannot be written back.
    pub(crate) fn control_snapshot(&self, id: i64) -> Option<ControlSnapshot> {
        let record = self.controlled_craft.get(&id)?;
        Some(ControlSnapshot {
            owner: self.ball(id)?.owner_id,
            controller: record.controller,
            controller_owner: record.controller_owner,
            control_epoch: record.control_epoch,
            membership: self.persistent_generation(id)?,
        })
    }

    /// Install control for a ball that is already present. A missing ball
    /// installs nothing. Rebinding the same item advances the epoch, but an
    /// owned contact stays exclusive: a new identity cannot replace it.
    pub(crate) fn bind_control(&mut self, id: i64, controller: Option<i64>, controller_owner: Option<i64>) -> bool {
        if self.ball(id).is_none() || self.controlled_craft.get(&id).is_some_and(|record| record.contact.is_some()) { return false; }
        if self.installed_squadron(id).is_some() { self.stop_fighter_abilities(id); }
        let control_epoch = crate::space::targeting::next_generation();
        self.controlled_craft.insert(id, ControlRecord { controller, controller_owner, control_epoch, contact: None });
        true
    }

    /// Drop the controller and advance the epoch. An already-owned contact
    /// claim stays so its completion can finish; the owner is unchanged.
    pub(crate) fn lose_control(&mut self, id: i64) -> bool {
        if !self.controlled_craft.contains_key(&id) { return false; }
        if self.installed_squadron(id).is_some() { self.stop_fighter_abilities(id); }
        let Some(record) = self.controlled_craft.get_mut(&id) else { return false };
        record.controller = None;
        record.controller_owner = None;
        record.control_epoch = crate::space::targeting::next_generation();
        true
    }

    /// Remove the identity. The caller has already dropped the ball or is
    /// replacing it; a later bind starts a new record.
    pub(crate) fn remove_control(&mut self, id: i64) -> Option<ControlRecord> {
        if self.controlled_craft.contains_key(&id) && self.installed_squadron(id).is_some() { self.stop_fighter_abilities(id); }
        self.controlled_craft.remove(&id)
    }

    /// The character responsible for combat from this ball: its pilot, or
    /// the live owner of a controlled craft. Requires the ball.
    pub(crate) fn combat_owner(&self, id: i64) -> Option<i64> {
        let ball = self.ball(id)?;
        ball.char_id.or_else(|| self.controlled_craft.contains_key(&id).then(|| self.craft_owner(id)).flatten())
    }
}
