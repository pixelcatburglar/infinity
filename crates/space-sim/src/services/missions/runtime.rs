//! Real inventory and progress capabilities for mission transactions.
//! Delegates custody, locking and deposits to the existing server inventory owner.
use infinity_social::missions::{inventory::{MissionInventory, Preparation}, mechanics::MissionEvents};
use infinity_storage::{Executor, dao::items::parent_locks::{LockRequest, LockedItems}};
use infinity_service::call::CallError;
use infinity_sde::Sde;
use infinity_core::consts::FLAG_HANGAR;
use std::sync::Arc;
use crate::{db::outbox::Outbox, lua::events::GameEvent, services::{items, inventory::{destination::Destination, hold_storage::CapacitySource}}};

pub struct MissionDepositPreparation(items::DepositPreparation);
impl Preparation for MissionDepositPreparation {
    fn is_excluded(&self) -> bool { self.0.is_excluded() }
    fn candidate_request(&self) -> Option<LockRequest> { self.0.candidate_request() }
}

impl<E: Send> MissionInventory for Outbox<E> {
    type Preparation = MissionDepositPreparation;
    async fn capture(ex: &(impl Executor + ?Sized), sde: &Sde, owner: i64, station: i64, type_id: i32) -> Result<Self::Preparation, CallError> {
        Ok(MissionDepositPreparation(items::DepositPreparation::capture(ex, sde, &Destination::owned(owner, station, FLAG_HANGAR), type_id).await?))
    }
    async fn deposit_prepared(&mut self, ex: &(impl Executor + ?Sized), sde: &Arc<Sde>, preparation: &mut Self::Preparation, quantity: i64, locks: Option<&LockedItems<'_>>) -> Result<(), CallError> {
        items::deposit_prepared(ex, sde, self, &mut preparation.0, quantity, 0, locks, None, Default::default(), CapacitySource::Current).await.map(|_| ())
    }
    async fn deposit(&mut self, ex: &(impl Executor + ?Sized), sde: &Arc<Sde>, owner: i64, station: i64, type_id: i32, quantity: i64) -> Result<(), CallError> {
        items::deposit(ex, sde, self, &Destination::owned(owner, station, FLAG_HANGAR), type_id, quantity, 0).await.map(|_| ())
    }
}

impl<E: Send> MissionEvents for Outbox<E> {
    fn mission_accepted(&mut self, char_id: i64, agent_id: i64, mission_id: i32) {
        self.event(GameEvent::MissionAccepted { char_id, agent_id, mission_id });
    }
    fn mission_completed(&mut self, char_id: i64, agent_id: i64, mission_id: i32) {
        self.event(GameEvent::MissionCompleted { char_id, agent_id, mission_id });
    }
}
