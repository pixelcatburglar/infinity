//! Real crate custody, reachability, capacity and depot adapters.
//! Captured proofs and full parent lock guards remain owned by the server transaction.
use infinity_economy::crates::opening::OpeningAccess;
use infinity_service::{call::{db_err, CallError}, identity::Identity};
use infinity_storage::{Executor, dao::items::{loading::Item, parent_locks::LockedItems}};
use infinity_sde::Sde;
use crate::{db::outbox::Outbox, services::inventory::{self, access::Container, notifications::{Audience, ResolvedAudience}, reachability::{Reachability, CanObserved}}};
use marshal::Value;
use std::{future::Future, sync::Arc};

pub(super) struct Runtime<'a> { pub identity: &'a Identity, pub reach: &'a Reachability, pub container: &'a Container, pub audience: &'a Audience }
pub(super) struct Permit<'tx> { _locks: LockedItems<'tx>, can_before: Option<(bool, CanObserved)> }
use crate::services::items::is_static_location;
impl<E: Send> OpeningAccess<Outbox<E>> for Runtime<'_> {
    type Permit<'tx> = Permit<'tx>;
    type Audience = ResolvedAudience;
    type Empty = Option<(i64, bool, CanObserved)>;
    fn lock<'tx, X: Executor + ?Sized>(&self, tx: &'tx X, sde: &Sde, source: &Item, destination: (i64, i32)) -> impl Future<Output = Result<Permit<'tx>, CallError>> + Send {
        async move {
            let source_id = source.item_id;
            let (destination_location, _) = destination;
            use infinity_storage::dao::items::parent_locks::{LockRequest, LockStrength};
            let source_lineage = if is_static_location(&sde, source.location_id) {
                Vec::new()
            } else {
                infinity_storage::dao::items::deliveries::ancestry(tx, source.location_id).await.map_err(db_err)?
            };
            let destination_lineage = if destination_location == source.location_id
                || is_static_location(&sde, destination_location) {
                Vec::new()
            } else {
                infinity_storage::dao::items::deliveries::ancestry(tx, destination_location).await.map_err(db_err)?
            };
            let mut requests = vec![LockRequest { item_id: source_id, strength: LockStrength::Update }];
            requests.extend(infinity_service::items::custody::parent_requests(&sde,
                source_lineage.iter().chain(destination_lineage.iter()).map(|row| (row.item_id, row.type_id)),
                LockStrength::Update, LockStrength::Share)?);
            if let Some(parent) = source_lineage.iter().find(|row| row.item_id == source.location_id)
                .filter(|row| infinity_service::items::custody::is_ordinary_container(&sde, row.type_id)) {
                requests.push(LockRequest { item_id: parent.item_id, strength: LockStrength::Update });
            }
            let _locks = infinity_service::items::custody::lock_items(tx, &sde, &requests, &[]).await?;
            let can_before = if let Some(token) = self.reach.depot_can(source.location_id) {
                Some((infinity_storage::dao::items::loot_rights::root(tx, source.location_id).await.map_err(db_err)?.ok_or_else(infinity_economy::crates::invalid_source)?.empty, token))
            } else { None };
            if (!is_static_location(&sde, source.location_id)
                && infinity_storage::dao::items::deliveries::ancestry(tx, source.location_id).await.map_err(db_err)? != source_lineage)
                || (destination_location != source.location_id && !is_static_location(&sde, destination_location)
                    && infinity_storage::dao::items::deliveries::ancestry(tx, destination_location).await.map_err(db_err)? != destination_lineage) {
                return Err(infinity_economy::crates::invalid_source());
            }
            Ok(Permit { _locks, can_before })
        }
    }
    fn authorize<X: Executor + ?Sized>(&self, tx: &X, sde: &Sde, current: &Item, destination: (i64, i32)) -> impl Future<Output = Result<i64, CallError>> + Send {
        async move {
            let (location, flag) = destination;
            let (allowed, _, _) = inventory::movement::authority::authorize_move(tx, sde, self.identity, self.reach, current, Some(current.location_id), self.container, Some(flag), false, None).await?.ok_or_else(infinity_economy::crates::invalid_source)?;
            if allowed.location != location || allowed.flag != flag || allowed.item_owner != self.identity.char_id { return Err(infinity_economy::crates::invalid_source()); }
            Ok(allowed.capacity_owner)
        }
    }
    fn audience<X: Executor + ?Sized>(&self, tx: &X, sde: &Sde) -> impl Future<Output = Result<ResolvedAudience, CallError>> + Send { self.audience.resolve(tx, sde) }
    fn capacity<'tx, X: Executor + ?Sized>(&self, tx: &'tx X, sde: &Arc<Sde>, source: &Item, destination: (i64, i32), capacity_owner: i64, quantities: &[(i32, i64)], amount: i32) -> impl Future<Output = Result<Option<LockedItems<'tx>>, CallError>> + Send {
        async move {
            let source_id = source.item_id;
            let same_hold = source.location_id == destination.0 && source.flag_id == destination.1;
            let mut additions: Vec<_> = quantities.iter().map(|(type_id, quantity)| inventory::hold_storage::Addition {
                type_id: *type_id, singleton: false, quantity: *quantity,
            }).collect();
            if same_hold && source.quantity > i64::from(amount) {
                additions.push(inventory::hold_storage::Addition {
                    type_id: source.type_id, singleton: false, quantity: source.quantity - i64::from(amount),
                });
            }
            let exclude = if same_hold { std::slice::from_ref(&source_id) } else { &[] };
            inventory::hold_storage::check_destination(tx, sde, capacity_owner, destination.0, destination.1, &additions, inventory::hold_storage::Replaced { items: exclude, reloads: &[] }, inventory::hold_storage::CapacitySource::Current).await
        }
    }
    fn source_changed(&self, outbox: &mut Outbox<E>, audience: &ResolvedAudience, source: &Item, changed: &Item, recipient: i64) {
        audience.item_change(outbox, source, changed, vec![(infinity_core::consts::IX_STACK_SIZE, Value::Int(source.quantity))], recipient);
    }
    fn empty<'tx, X: Executor + ?Sized>(&self, tx: &X, permit: &Self::Permit<'tx>, source: &Item) -> impl Future<Output = Result<Self::Empty, CallError>> + Send {
        async move {
            Ok(if let Some((before, token)) = permit.can_before {
                let after = infinity_storage::dao::items::loot_rights::root(tx, source.location_id).await.map_err(db_err)?.ok_or_else(infinity_economy::crates::invalid_source)?.empty;
                (before != after).then_some((source.location_id, after, token))
            } else { None })
        }
    }
}
