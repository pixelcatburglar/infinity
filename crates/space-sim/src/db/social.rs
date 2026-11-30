//! Concrete social capabilities over the server's existing database, outbox and World.
//! Gateway encoding, publication gates and live skill expiry remain runtime-owned.
use std::{future::Future, sync::Arc};
use infinity_service::call::CallError;
use infinity_social::skill_plans::runtime::{PlanDatabase, PlanOutbox, PlanRuntime};
use infinity_sde::Sde;
use crate::{db::{Db, outbox::{self, Outbox}}, gateway::notices::GatewayNotice, space::World};

impl PlanDatabase for Db {
    type Outbox = Outbox;
    fn wake_recovery() { crate::scheduler::wake(); }
}

impl PlanOutbox for Outbox {
    type Notice = GatewayNotice;
    fn notify_gateway(&mut self, notice: Self::Notice) { Outbox::notify_gateway(self, notice); }
}

impl PlanRuntime for World {
    type Database = Db;
    type PublicationGuard = tokio::sync::OwnedMutexGuard<()>;

    fn corporation_publication(&self, corporation: i64) -> impl Future<Output = Self::PublicationGuard> + Send {
        async move { self.notice_hub().corporation_publication(corporation).await }
    }
    fn dispatch<T>(&self, value: T, outbox: Outbox) -> Result<T, CallError> {
        outbox::dispatch_world(value, outbox, self)
    }
    fn advance_expired(&self, db: &Db, character: i64, now: i64) -> impl Future<Output = Result<(), CallError>> + Send {
        crate::services::skills::expert_systems::advance_expired(db, self, self.sde(), character, now, |notice| notice.dispatch(self, None))
    }
    fn sde(&self) -> &Arc<Sde> { World::sde(self) }
}
