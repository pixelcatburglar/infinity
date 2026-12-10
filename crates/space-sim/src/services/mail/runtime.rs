//! Concrete communication capabilities backed by the real World and managed outbox.
//! Closed mail, calendar and bookmark operations use the existing transaction runner.
use infinity_service::call::CallError;
use infinity_social::mail::runtime::CommunicationRuntime;
use crate::{db::outbox::{dispatch_world, Outbox}, space::World};

impl CommunicationRuntime for World {
    type Outbox = Outbox;
    fn dispatch<T>(&self, value: T, outbox: Self::Outbox) -> Result<T, CallError> {
        dispatch_world(value, outbox, self)
    }
    fn online_pilots(&self) -> Vec<i64> { World::online_pilots(self) }
}

impl<E: Send> infinity_social::mail::runtime::MailEvents for Outbox<E> {
    fn mail_sent(&mut self, char_id: i64, message_id: i64, occurred_at: i64) {
        self.event_from(crate::db::outbox::SourceKey::new("MailSent", message_id), crate::lua::events::GameEvent::MailSent { char_id, message_id, occurred_at });
    }
}
