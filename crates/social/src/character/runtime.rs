//! Host capabilities for character notifications and the existing agent catalogue.
//! No runtime state or second transaction runner is held by this context.
use infinity_service::{call::CallError, outbox::Notifications};
use infinity_sde::Sde;
use std::sync::Arc;
pub trait ContactEvents: Notifications {
    fn contact_added(&mut self, owner: i64, contact_id: i64, occurred_at: i64);
}
pub trait CharacterRuntime: Sync {
    type Outbox: Default + ContactEvents + infinity_economy::wallets::WalletEvents + Send;
    fn dispatch<T>(&self, value: T, outbox: Self::Outbox) -> Result<T, CallError>;
    fn is_agent(&self, id: i64) -> bool;
}
pub struct Context<'a, C, R: CharacterRuntime> {
    pub db: &'a C,
    pub sde: &'a Arc<Sde>,
    pub session: &'a infinity_core::session::Session,
    pub runtime: &'a R,
    pub user_id: i64,
}
