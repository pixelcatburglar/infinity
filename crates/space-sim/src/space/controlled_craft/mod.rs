//! Shared control identity for drones and fighters.
//!
//! The record stores the controller item, the controlling character and the
//! control epoch. The craft's owner is the live ball owner, never a second
//! copy on the record. Domain quotas, orders and distances stay in their own
//! modules; this module only binds identity, the publication fence and the
//! exclusive contact claim.

mod contact;
mod control;

pub(crate) use control::{ControlRecord, ControlSnapshot};
