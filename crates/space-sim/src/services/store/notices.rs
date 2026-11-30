//! Real store sender capability over the existing Outbox.
//! Account sender lookup occurs while the purchase operation queues its notice;
//! seasonal rewards instead use the sender captured before the transaction.
use infinity_economy::store::StoreNotices;
use crate::{db::outbox::Outbox, live_sessions, space::NotifyTx};
impl<E: Send> StoreNotices for Outbox<E> {
    type Sender = NotifyTx;
    fn redeeming_account(&mut self, recipient: i64) {
        if let Some(sender) = live_sessions::sender(recipient) {
            self.notify_sender(sender, "OnRedeemingQueueUpdated", vec![]);
        }
    }
    fn redeeming_sender(&mut self, sender: NotifyTx) {
        self.notify_sender(sender, "OnRedeemingQueueUpdated", vec![]);
    }
}
