//! Workforce engine shared by the typed gateway and lifecycle boundaries.
//! Mirrors workforce/client/external_messenger.py. Durable configuration/state use
//! game.sov_workforce and the existing Hub/epoch authority; no workforce wallet,
//! power network, upgrade allocation or den simulation is created here.
pub mod model;
pub(crate) mod network;
pub(crate) mod notices;
mod operations;
pub use operations::{configure, get_configuration, get_state, get_networkable_hubs};
use std::sync::Arc;
#[derive(Clone)]
pub struct Resources {
    pub db: crate::db::Db,
    pub sde: Arc<infinity_sde::Sde>,
    pub world: Arc<crate::space::World>,
}
