//! Real character transaction effects, dispatched through the existing World outbox.
use infinity_service::call::CallError;
impl infinity_social::character::runtime::CharacterRuntime for crate::space::World {
    type Outbox = crate::db::outbox::Outbox;
    fn dispatch<T>(&self, value: T, outbox: Self::Outbox) -> Result<T, CallError> {
        crate::db::outbox::dispatch_world(value, outbox, self)
    }
    fn is_agent(&self, id: i64) -> bool { crate::services::missions::agent(id).is_some() }
}

impl<E: Send> infinity_social::character::runtime::ContactEvents for crate::db::outbox::Outbox<E> {
    fn contact_added(&mut self, char_id: i64, contact_id: i64, occurred_at: i64) {
        let source = crate::db::outbox::SourceKey::canonical("ContactAdded", format_args!("{char_id}:{contact_id}:{occurred_at}"), occurred_at);
        self.event_from(source, crate::lua::events::GameEvent::ContactAdded { char_id, contact_id, occurred_at });
    }
}

impl infinity_social::character::repair_runtime::RepairFit for crate::services::fit::Fit {
    fn value(&self, key: infinity_dogma::Key, attribute: i32) -> f64 { self.dogma.value(key, attribute) }
}

impl infinity_social::character::repair_runtime::RepairRuntime for crate::space::World {
    type Fit = crate::services::fit::Fit;
    async fn load_fit(ex: &(impl infinity_storage::Executor + ?Sized), sde: std::sync::Arc<infinity_sde::Sde>, owner: i64, ship: i64) -> Result<Self::Fit, CallError> {
        crate::services::fit::Fit::load(ex, sde, owner, ship).await
    }
    async fn lock_items<'a>(ex: &'a (impl infinity_storage::Executor + ?Sized), sde: &infinity_sde::Sde, requests: &[infinity_storage::dao::items::parent_locks::LockRequest]) -> Result<infinity_storage::dao::items::parent_locks::LockedItems<'a>, CallError> {
        infinity_service::items::custody::lock_items(ex, sde, requests, &[]).await
    }
}
