//! Office Projects inventory deposits through one whole-batch transaction.
//! Mirrors invCache Add/MultiAdd and BaseCorpContainer's goal-delivery checks.
//! Uses the canonical custody/ancestry and movement primitives; policy matching
//! is prepared outside locks, and no physical split precedes full validation.
use std::sync::Arc;
use infinity_core::{consts::{CATEGORY_SHIP, FLAG_CORP_GOAL_DELIVERIES, TYPE_OFFICE}, messages};
use infinity_service::{call::{db_err, notify_error, CallError}, identity::Identity, items::{custody, load_items}};
use infinity_storage::{Executor, dao::{items::{self, deliveries::LineageRow, loading::{Item, ItemQuery}, parent_locks::LockedItems}, offices::Lease}};
use crate::{db::outbox::Outbox, services::{effects::online::{OnlineFences, OnlinePolicy}, projects::{self, delivery::PreparedBatch}}};
use super::{access::Container, destination::{Custody, Destination}, movement, reachability::{Endpoint, Reachability}};
mod fitted;

struct Prepared {
    identity: Identity,
    lease: Lease,
    items: Vec<Item>,
    quantities: Vec<i64>,
    lineage: Vec<LineageRow>,
    source: Option<i64>,
    reach: Reachability,
    projects: PreparedBatch,
    fittings: fitted::Fittings,
    secure_session: Option<i64>,
}


/// Parse the complete selection, never silently discard a malformed batch member.
fn selections(call: &infinity_service::call::Call<'_>) -> Result<(Vec<i64>, Option<i64>, Option<i64>), CallError> {
    let ids = match call.method {
        "Add" => vec![call.args.first().and_then(marshal::Value::as_int).filter(|id| *id > 0).ok_or_else(stale)?],
        "MultiAdd" => call.args.first().and_then(marshal::Value::items).ok_or_else(stale)?
            .iter().map(|value| value.as_int().filter(|id| *id > 0).ok_or_else(stale)).collect::<Result<Vec<_>, _>>()?,
        _ => return Err(stale()),
    };
    let source = call.args.get(1).filter(|value| !value.is_none())
        .map(|value| value.as_int().filter(|id| *id > 0).ok_or_else(stale)).transpose()?;
    let quantity = if call.method == "Add" {
        call.kwargs.get("qty").or_else(|| call.kwargs.get("quantity")).filter(|value| !value.is_none())
            .map(|value| value.as_int().filter(|quantity| *quantity > 0).ok_or_else(stale)).transpose()?
    } else { None };
    Ok((ids, source, quantity))
}
fn stale() -> CallError { notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION) }

#[derive(Debug)]
enum TxError { Stale, Call(CallError) }
impl From<CallError> for TxError { fn from(error: CallError) -> Self { Self::Call(error) } }
impl From<infinity_storage::Error> for TxError { fn from(error: infinity_storage::Error) -> Self { Self::Call(db_err(error)) } }
impl From<projects::Error> for TxError {
    fn from(error: projects::Error) -> Self {
        match error { projects::Error::Conflict => Self::Stale, other => Self::Call(other.into()) }
    }
}
impl infinity_storage::transaction::TransactionError for TxError {
    fn is_retryable_transaction(&self) -> bool {
        match self { Self::Stale => false, Self::Call(error) => infinity_storage::transaction::TransactionError::is_retryable_transaction(error) }
    }
}

/// One trusted operation timestamp survives outside-lock repreparation; lease
/// and deadline admission still use the real clock under transaction authority.
pub(in crate::services) async fn deposit_at(c: &crate::client::Client, call: &infinity_service::call::Call<'_>, container: &Container, at: i64) -> Result<marshal::Value, CallError> {
    let (ids, source, quantity) = selections(call)?;
    if ids.is_empty() { return Ok(marshal::Value::None); }
    let identity = Identity::from_session(&c.session);
    if identity.char_id == 0 || identity.station_id.is_none() { return Err(stale()); }
    let resources = projects::Resources::from_world(&c.world).map_err(CallError::from)?;
    let policy = OnlinePolicy::from_identity(&identity, c.notify_tx.clone())?;
    loop {
        let prepared = Arc::new(Prepared::capture(&resources, identity, container, ids.clone(), source, quantity).await?);
        let fences = crate::services::effects::online::capture_online_fences(&c.world, &[identity.char_id]).await;
        let world = Arc::clone(&c.world);
        let sender = c.notify_tx.clone();
        let _market = infinity_economy::market::lock().await;
        let result = resources.db.transaction::<_, _, TxError, Outbox<movement::MoveEffect>, _, _, _>(|tx, outbox| {
            let prepared = Arc::clone(&prepared);
            let sde = Arc::clone(&resources.sde);
            let policy = policy.clone();
            let fences = fences.clone();
            Box::pin(async move {
                infinity_storage::dao::lua_content::activations::lock_namespace(tx, projects::NAMESPACE, false).await?;
                infinity_storage::dao::projects::admission::source(tx, &[identity.corp_id], &[identity.char_id]).await?;
                if !infinity_storage::dao::corporations::registry::lock_admission(tx, &[], &[identity.corp_id], &[identity.char_id]).await? {
                    return Err(TxError::Stale);
                }
                prepared.execute_in(tx, &sde, outbox, &policy, &fences, at).await
            })
        }, move |moved, outbox| async move {
            crate::scheduler::wake();
            movement::dispatch_move(moved, outbox, &world, |notification|
                crate::services::effects::online::dispatch_notification(notification, &world, &sender, Some(identity.char_id))).map_err(TxError::Call)
        }).await;
        match result {
            Ok(moved) => return if call.method == "Add" { moved.first().copied().map(marshal::Value::Int).ok_or_else(stale) } else { Ok(marshal::Value::None) },
            // Same outside-lock reprepare boundary as prepared daily settlement.
            Err(TxError::Stale) => continue,
            Err(TxError::Call(error)) => return Err(error),
        }
    }
}
impl Prepared {
    /// Capture the complete physical and project candidate set before acquiring locks.
    async fn capture(resources: &projects::Resources, identity: Identity, container: &Container,
        mut ids: Vec<i64>, source: Option<i64>, quantity: Option<i64>) -> Result<Self, CallError> {
        let Container::Item(office) = container else { return Err(stale()); };
        let lease = infinity_storage::dao::offices::get(&resources.db, *office).await.map_err(db_err)?.ok_or_else(stale)?;
        if identity.station_id != Some(lease.station_id) || identity.corp_id != lease.corporation_id
            || resources.sde.map.station(lease.station_id).is_none()
            || !lease.is_active(infinity_core::time::filetime_now()) { return Err(stale()); }
        ids.sort_unstable(); ids.dedup();
        if ids.is_empty() { return Err(stale()); }
        let items = load_items(&resources.db, &resources.sde, ItemQuery::Ids(&ids)).await.map_err(db_err)?;
        if items.len() != ids.len() { return Err(stale()); }
        let mut quantities = Vec::with_capacity(items.len());
        for item in &items {
            let available = infinity_service::item_volume::stack_size(item.singleton, item.quantity);
            let take = quantity.unwrap_or(available);
            if take <= 0 || take > available || source.is_some_and(|source| source != item.location_id)
                || item.location_id == *office && item.flag_id == FLAG_CORP_GOAL_DELIVERIES { return Err(stale()); }
            quantities.push(take);
        }
        let projects = PreparedBatch::prepare(resources, identity.char_id, identity.corp_id, *office,
            items.iter().zip(&quantities).map(|(item, &quantity)| (item.type_id, quantity as u64)).collect()).await.map_err(CallError::from)?;
        let mut origins = ids; origins.push(*office); origins.sort_unstable(); origins.dedup();
        let lineage = items::deliveries::ancestry_many(&resources.db, &origins).await.map_err(db_err)?;
        if !lineage.iter().any(|row| row.ancestor.item_id == *office && row.ancestor.type_id == TYPE_OFFICE
            && row.ancestor.owner_id == lease.corporation_id && row.ancestor.location_id == lease.station_id
            && row.ancestor.singleton && row.ancestor.quantity == 1) { return Err(stale()); }
        let mut endpoints: Vec<_> = items.iter().map(|item| Endpoint { location: item.location_id, flag: item.flag_id }).collect();
        endpoints.push(Endpoint { location: *office, flag: FLAG_CORP_GOAL_DELIVERIES });
        let reach = Reachability::capture(&identity, &resources.db, &resources.world, identity.system_id, &endpoints).await?;
        let fittings = fitted::Fittings::capture(&resources.db, &resources.sde, &items, &lineage).await?;
        let secure_session = resources.world.online_session(identity.char_id).map(|session| session.session_id);
        Ok(Self { identity, lease, items, quantities, lineage, source, reach, projects, fittings, secure_session })
    }

    /// Project row locks precede the canonical complete custody union.
    /// The caller first owns the approved shared project/organization admission.
    async fn prelock_in<'tx>(&self, tx: &'tx (impl Executor + ?Sized), sde: &infinity_sde::Sde) -> Result<LockedItems<'tx>, TxError> {
        self.projects.prelock_in(tx).await?;
        let ids: Vec<_> = self.items.iter().map(|item| item.item_id).collect();
        let mut requests = custody::custody_requests(sde, &ids, &self.lineage)?;
        requests.extend(self.fittings.requests());
        custody::lock_items(tx, sde, &requests, &[]).await.map_err(|error| match error {
            CallError::User { .. } => TxError::Stale, other => TxError::Call(other),
        })
    }

    /// No mutation occurs until *all* source, custody, quantity and policy checks pass.
    async fn validate_in(&self, tx: &(impl Executor + ?Sized), sde: &Arc<infinity_sde::Sde>, locks: &LockedItems<'_>, at: i64) -> Result<projects::delivery::Allocation, TxError> {
        let now = infinity_core::time::filetime_now();
        let current = infinity_storage::dao::offices::get(tx, self.lease.office_id).await.map_err(db_err)?;
        if current != Some(self.lease) { return Err(TxError::Stale); }
        if !self.lease.is_active(now) { return Err(stale().into()); }
        let office = locks.row(self.lease.office_id).ok_or_else(stale)?;
        if office.type_id != TYPE_OFFICE || office.owner_id != self.lease.corporation_id
            || office.location_id != self.lease.station_id || !office.singleton || office.quantity != 1
            || office.jump_clone_id.is_some() { return Err(TxError::Stale); }
        let mut origins: Vec<_> = self.items.iter().map(|item| item.item_id).collect();
        origins.push(self.lease.office_id); origins.sort_unstable(); origins.dedup();
        if items::deliveries::ancestry_many(tx, &origins).await.map_err(db_err)? != self.lineage { return Err(TxError::Stale); }
        if infinity_storage::dao::skyhooks::custody(tx, &origins).await.map_err(db_err)?
            || infinity_storage::dao::mercenary_dens::custody(tx, &origins).await.map_err(db_err)?
            || infinity_storage::dao::sov_upgrades::custody(tx, &origins).await.map_err(db_err)? { return Err(stale().into()); }
        let destination = Destination::owned(self.lease.corporation_id, self.lease.office_id, FLAG_CORP_GOAL_DELIVERIES);
        let mut endpoints: Vec<_> = self.items.iter().map(|item| Endpoint { location: item.location_id, flag: item.flag_id }).collect();
        endpoints.push(Endpoint { location: destination.location, flag: destination.flag });
        let mut sources = vec![true; self.items.len()]; sources.push(false);
        let checked = self.reach.inspect_mixed(tx, sde, &endpoints, &sources).await?;
        if checked.admitted.iter().any(|allowed| !allowed) { return Err(stale().into()); }
        pristine(tx, sde, &self.items, &self.projects).await?;
        let mut sources_checked = std::collections::BTreeSet::new();
        for (item, &quantity) in self.items.iter().zip(&self.quantities) {
            if !locks.row(item.item_id).is_some_and(|row| row.jump_clone_id.is_none() && row.matches_item_metadata(item)) { return Err(TxError::Stale); }
            if item.category_id == i64::from(CATEGORY_SHIP) && item.singleton
                || !load_items(tx, sde, ItemQuery::Location(item.item_id)).await.map_err(db_err)?.is_empty()
                || items::inventory::has_clone_child(tx, &[item.item_id]).await.map_err(db_err)? {
                return Err(self.projects.refusal(item.type_id, None).into());
            }
            if item.singleton && super::secure::secure_type(sde, item.type_id) {
                super::secure::check_open(tx, sde, item.item_id, item.owner_id, self.identity.char_id, self.secure_session).await?;
            }
            if sources_checked.insert((item.location_id, item.flag_id, item.owner_id))
                && movement::authority::authorized_source(tx, sde, item, self.source, self.identity.char_id,
                    self.identity.station_id, self.identity.system_id, false, None, None, None).await?.is_none() { return Err(stale().into()); }
            let available = infinity_service::item_volume::stack_size(item.singleton, item.quantity);
            let _ = movement::validation::validate(tx, sde, item, &destination, (quantity < available).then_some(quantity), Custody::Preserve, locks).await?;
        }
        self.projects.allocate(at, now).map_err(TxError::Call)
    }

    /// All policy, custody, quantity and fitting preflight finishes before mutation.
    async fn execute_in(&self, tx: &(impl Executor + ?Sized), sde: &Arc<infinity_sde::Sde>,
        outbox: &mut Outbox<movement::MoveEffect>, policy: &OnlinePolicy, fences: &OnlineFences, at: i64,
    ) -> Result<Vec<i64>, TxError> {
        let locks = self.prelock_in(tx, sde).await?;
        let allocation = self.validate_in(tx, sde, &locks, at).await?;
        let destination = Destination::owned(self.lease.corporation_id, self.lease.office_id, FLAG_CORP_GOAL_DELIVERIES);
        let mut fittings = self.fittings.validate_in(tx, sde, &self.identity, &self.items, &self.projects, &destination, policy, fences).await?;
        if !self.lease.is_active(infinity_core::time::filetime_now()) { return Err(stale().into()); }
        let mut moved = Vec::with_capacity(self.items.len());
        for (item, &quantity) in self.items.iter().zip(&self.quantities) {
            let available = infinity_service::item_volume::stack_size(item.singleton, item.quantity);
            let id = if fittings.unfit_in(tx, sde, outbox, item, &destination, &locks, policy, fences).await? {
                item.item_id
            } else {
                movement::move_core(tx, sde, outbox, item, &destination, (quantity < available).then_some(quantity),
                    Custody::Preserve, &locks, None, None, self.identity.char_id).await?.ok_or_else(stale)?
            };
            outbox.event(crate::lua::events::GameEvent::ItemsMoved {
                char_id: self.identity.char_id, item_id: id, from_location_id: item.location_id,
                to_location_id: destination.location, quantity,
            });
            moved.push(id);
        }
        fittings.finish_in(tx, sde, outbox, &self.identity, fences).await?;
        if !self.lease.is_active(infinity_core::time::filetime_now()) { return Err(stale().into()); }
        allocation.apply_in(tx, outbox, at).await?;
        Ok(moved)
    }
}

async fn pristine(tx: &(impl Executor + ?Sized), sde: &infinity_sde::Sde, rows: &[Item], projects: &PreparedBatch) -> Result<(), CallError> {
    use infinity_core::consts::dogma::{ATTR_ARMOR_DAMAGE, ATTR_HULL_DAMAGE, ATTR_SHIELD_CAPACITY, ATTR_SHIELD_CHARGE};
    let ids: Vec<_> = rows.iter().map(|item| item.item_id).collect();
    let physical: Vec<_> = ids.iter().map(|&id| infinity_storage::dao::repairable_ship::ItemId::new(id).ok_or_else(stale)).collect::<Result<_, _>>()?;
    let life = items::service_life::get_many(tx, &physical).await.map_err(db_err)?;
    let overrides = items::dogma::overrides_for(tx, &ids).await.map_err(db_err)?;
    for item in rows {
        let damaged = overrides.iter().any(|row| row.item_id == item.item_id
            && matches!(row.attribute_id, ATTR_ARMOR_DAMAGE | ATTR_HULL_DAMAGE) && row.value > 0.0);
        let shield = overrides.iter().find(|row| row.item_id == item.item_id && row.attribute_id == ATTR_SHIELD_CHARGE);
        let max_shield = overrides.iter().find(|row| row.item_id == item.item_id && row.attribute_id == ATTR_SHIELD_CAPACITY).map(|row| row.value)
            .or_else(|| sde.types.get(item.type_id).and_then(|ty| ty.attribute(ATTR_SHIELD_CAPACITY))).unwrap_or(0.0);
        if damaged || shield.is_some_and(|row| row.value < max_shield)
            || life.iter().any(|(id, damage)| id.get() == item.item_id && *damage > 0.0) {
            return Err(projects.refusal(item.type_id, None));
        }
    }
    Ok(())
}
