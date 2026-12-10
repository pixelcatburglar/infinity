//! Real station-industry inventory and scheduler adapters.
//! Custody locks, capacity checks and deposits use the shared inventory implementation.
use infinity_economy::industry::runtime::{IndustryRuntime, ManufacturingEvents};
use infinity_service::{call::CallError, facts::FactContext};
use infinity_storage::{Executor, dao::{industry::Job, items::{loading::Item, parent_locks::{LockedItems, LockRequest}, deliveries::LineageRow}}};
use infinity_sde::Sde;
use crate::{db::outbox::{Outbox, SourceKey}, lua::events::GameEvent, services::{inventory, items}};
use std::{future::Future, sync::Arc};

pub(super) struct Runtime;
impl<E: Send> IndustryRuntime<Outbox<E>> for Runtime {
    fn custody_requests(sde: &Sde, ids: &[i64], lineage: &[LineageRow]) -> Result<Vec<LockRequest>, CallError> {
        infinity_service::items::custody::custody_requests(sde, ids, lineage)
    }
    fn lock_items<'tx>(ex: &'tx (impl Executor + ?Sized), sde: &Sde, requests: &[LockRequest], optional: &[i64]) -> impl Future<Output = Result<LockedItems<'tx>, CallError>> + Send {
        infinity_service::items::custody::lock_items(ex, sde, requests, optional)
    }
    fn ensure_materials_mutable(ex: &(impl Executor + ?Sized), sde: &Sde, locks: &LockedItems<'_>, ids: &[i64]) -> impl Future<Output = Result<(), CallError>> + Send {
        async move {
            let frozen = infinity_social::corps::item_locks::locked_blueprints(sde, locks, ids)?;
            infinity_social::corps::item_locks::ensure_mutable(ex, &frozen).await
        }
    }
    fn split_stack(ex: &(impl Executor + ?Sized), sde: &Sde, locks: Option<&LockedItems<'_>>, item: &Item, quantity: i64, owner: i64, location: i64, flag: i32, singleton: bool) -> impl Future<Output = Result<i64, CallError>> + Send {
        inventory::stacks::split_stack(ex, sde, locks, item, quantity, owner, location, flag, singleton)
    }
    fn check_copies<'tx>(ex: &'tx (impl Executor + ?Sized), sde: &Arc<Sde>, j: &Job, type_id: i32, count: i32) -> impl Future<Output = Result<Option<LockedItems<'tx>>, CallError>> + Send {
        async move {
            let additions: Vec<_> = (0..count).map(|_| inventory::hold_storage::Addition { type_id, singleton: true, quantity: 1 }).collect();
            inventory::hold_storage::check_destination(ex, sde, j.owner, j.output_location, j.output_flag, &additions, Default::default(), inventory::hold_storage::CapacitySource::Current).await
        }
    }
    fn deposit_product(ex: &(impl Executor + ?Sized), sde: &Arc<Sde>, outbox: &mut Outbox<E>, j: &Job, type_id: i32, quantity: i64, locks: &LockedItems<'_>) -> impl Future<Output = Result<(), CallError>> + Send {
        async move {
            let destination = inventory::destination::Destination::owned(j.owner, j.output_location, j.output_flag);
            let mut preparation = items::DepositPreparation::capture(ex, sde, &destination, type_id, j.soul_bound_owner).await?;
            items::deposit_prepared(ex, sde, outbox, &mut preparation, quantity, infinity_core::consts::LOCATION_JUNKYARD, Some(locks), None, Default::default(), inventory::hold_storage::CapacitySource::Current).await?;
            Ok(())
        }
    }
    fn schedule(ex: &(impl Executor + ?Sized), job: &Job) -> impl Future<Output = Result<(), CallError>> + Send { super::completion::schedule(ex, job) }
    fn cancel(ex: &(impl Executor + ?Sized), id: i64) -> impl Future<Output = Result<(), CallError>> + Send { super::completion::cancel(ex, id) }
}

impl<E: Send> ManufacturingEvents for Outbox<E> {
    fn manufacturing_installed(&mut self, char_id: i64, job_id: i64, owner_id: i64, owner_is_corporation: bool, product_type: i32, runs: i32, scheduled_quantity: i64, facility_id: i64, occurred_at: i64, context: FactContext) {
        self.event_from(SourceKey::new("ManufacturingInstalled", job_id), GameEvent::ManufacturingInstalled { char_id, job_id, owner_id, owner_is_corporation, product_type, runs, scheduled_quantity, facility_id, occurred_at, context });
    }
    fn manufacturing_delivered(&mut self, char_id: i64, installer_id: i64, job_id: i64, owner_id: i64, owner_is_corporation: bool, product_type: i32, quantity: i64, facility_id: i64, output_location_id: i64, occurred_at: i64, context: FactContext) {
        self.event_from(SourceKey::new("ManufacturingDelivered", job_id), GameEvent::ManufacturingDelivered { char_id, installer_id, job_id, owner_id, owner_is_corporation, product_type, quantity, facility_id, output_location_id, occurred_at, context });
    }
    fn industry_job_completed(&mut self, char_id: i64, delivered_by: i64, job_id: i64, owner_id: i64, activity_id: i32, successful_runs: i64, outputs: Vec<infinity_service::facts::IndustryOutput>, occurred_at: i64, context: FactContext) {
        self.event_from(SourceKey::new("IndustryJobCompleted", job_id), GameEvent::IndustryJobCompleted { char_id, delivered_by, job_id, owner_id, activity_id, successful_runs, outputs, occurred_at, context });
    }
}
