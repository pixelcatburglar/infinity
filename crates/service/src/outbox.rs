//! Static capabilities for enqueueing ordered effects in the caller-owned transaction outbox.
use marshal::Value;

pub trait Notifications: Send {
    fn notify_client(&mut self, event: &str, args: Vec<Value>);
    fn notify_pilot(&mut self, character: i64, event: &str, args: Vec<Value>);
}

/// Capture the active account sender once while enqueueing an ordered notification batch.
pub trait AccountNotifications: Send {
    fn notify_account(&mut self, user: i64, notices: impl IntoIterator<Item = (&'static str, Vec<Value>)>);
}

pub trait OperationSink<E>: Send {
    fn operation(&mut self, operation: E);
}
