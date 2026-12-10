//! Runtime resources for closed communication transactions.
//! The host supplies its existing transaction runner, notification outbox and online audience;
//! this module owns no runtime state, queue or transport connection.
use infinity_service::{call::CallError, outbox::Notifications};
use infinity_sde::Sde;
use std::sync::Arc;

pub trait MailEvents: Notifications {
    fn mail_sent(&mut self, owner: i64, message_id: i64, occurred_at: i64);
}

pub trait CommunicationRuntime: Sync {
    type Outbox: Default + MailEvents + infinity_economy::wallets::WalletEvents + Send;
    fn dispatch<T>(&self, value: T, outbox: Self::Outbox) -> Result<T, CallError>;
    fn online_pilots(&self) -> Vec<i64>;
}

pub struct Context<'a, C, R: CommunicationRuntime> {
    pub db: &'a C,
    pub sde: &'a Arc<Sde>,
    pub session: &'a infinity_core::session::Session,
    pub runtime: &'a R,
    pub user_id: i64,
}
