//! Required live inventory and scheduler capabilities for station industry.
//! Implementations use the real custody guards and existing Outbox; no state is retained here.
use infinity_storage::{Executor, dao::{industry::Job, items::{loading::Item, parent_locks::{LockedItems, LockRequest}, deliveries::LineageRow}}};
use infinity_service::{call::CallError, facts::FactContext};
use infinity_sde::Sde;
use std::{future::Future, sync::Arc};

pub trait ManufacturingEvents: Send {
    fn manufacturing_installed(&mut self, char_id: i64, job_id: i64, owner_id: i64, owner_is_corporation: bool, product_type: i32, runs: i32, scheduled_quantity: i64, facility_id: i64, occurred_at: i64, context: FactContext);
    fn manufacturing_delivered(&mut self, char_id: i64, installer_id: i64, job_id: i64, owner_id: i64, owner_is_corporation: bool, product_type: i32, quantity: i64, facility_id: i64, output_location_id: i64, occurred_at: i64, context: FactContext);
    fn industry_job_completed(&mut self, char_id: i64, delivered_by: i64, job_id: i64, owner_id: i64, activity_id: i32, successful_runs: i64, outputs: Vec<infinity_service::facts::IndustryOutput>, occurred_at: i64, context: FactContext);
}

pub trait IndustryRuntime<O>: Sync {
    fn custody_requests(sde: &Sde, ids: &[i64], lineage: &[LineageRow]) -> Result<Vec<LockRequest>, CallError>;
    fn lock_items<'tx>(ex: &'tx (impl Executor + ?Sized), sde: &Sde, requests: &[LockRequest], optional: &[i64]) -> impl Future<Output = Result<LockedItems<'tx>, CallError>> + Send;
    fn ensure_materials_mutable(ex: &(impl Executor + ?Sized), sde: &Sde, locks: &LockedItems<'_>, ids: &[i64]) -> impl Future<Output = Result<(), CallError>> + Send;
    fn split_stack(ex: &(impl Executor + ?Sized), sde: &Sde, locks: Option<&LockedItems<'_>>, item: &Item, quantity: i64, owner: i64, location: i64, flag: i32, singleton: bool) -> impl Future<Output = Result<i64, CallError>> + Send;
    fn check_copies<'tx>(ex: &'tx (impl Executor + ?Sized), sde: &Arc<Sde>, job: &Job, type_id: i32, count: i32) -> impl Future<Output = Result<Option<LockedItems<'tx>>, CallError>> + Send;
    fn deposit_product(ex: &(impl Executor + ?Sized), sde: &Arc<Sde>, outbox: &mut O, job: &Job, type_id: i32, quantity: i64, locks: &LockedItems<'_>) -> impl Future<Output = Result<(), CallError>> + Send;
    fn schedule(ex: &(impl Executor + ?Sized), job: &Job) -> impl Future<Output = Result<(), CallError>> + Send;
    fn cancel(ex: &(impl Executor + ?Sized), id: i64) -> impl Future<Output = Result<(), CallError>> + Send;
}
