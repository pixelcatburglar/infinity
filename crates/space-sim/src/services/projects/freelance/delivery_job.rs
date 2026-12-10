//! Durable freelance station-escrow settlement through the existing scheduler.
//! Mirrors itemdelivery status/notices; reads funded projects, participation and
//! game.freelance_project_deliveries. Accepted goods, progress, earned rewards,
//! returns and terminal status commit together. No space timer or recovery loop.
use std::{future::Future, pin::Pin, sync::Arc};
use infinity_core::consts::{FLAG_CAPSULEER_DELIVERIES, FLAG_HANGAR};
use infinity_service::{call::CallError, identity::Identity, items::{custody, load_items}};
use infinity_storage::{Executor, dao::{items::{self, deliveries::LineageRow, loading::{Item, ItemQuery}}, projects::{self, freelance::deliveries}}, jobs::Job};
use crate::{db::{Db, outbox::{self, Outbox}}, services::inventory::{access::Container, destination::Destination, hold_storage::{self, Addition, CapacitySource, Replaced}, movement, reachability::{Endpoint, Reachability}}, space::World};
use super::{delivery::{Policy, physical}, participation};
use super::super::{Error, Resources, model, rewards};

/// Server scheduler identity; one durable job per actual delivery UUID.
pub(crate) const KIND: &str = "freelance_projects.delivery";
pub(crate) fn run(db: Db, world: Arc<World>, job: Job) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send>> {
    Box::pin(async move {
        let payload: serde_json::Value = serde_json::from_str(&job.payload)?;
        let id = payload.get("delivery").and_then(serde_json::Value::as_str).ok_or_else(|| anyhow::anyhow!("missing station delivery identity"))?;
        model::uuid(id).map_err(|error| anyhow::anyhow!("invalid station delivery UUID: {error:?}"))?;
        anyhow::ensure!(job.kind == KIND && job.id == format!("{KIND}:{id}"), "invalid station delivery job identity");
        let mut resources = Resources::from_world(&world).map_err(|error| anyhow::anyhow!("station delivery resources: {error:?}"))?;
        resources.db = db;
        settle(&resources, id).await.map_err(|error| anyhow::anyhow!("station delivery settlement: {error:?}"))
    })
}

struct ReturnSource {
    identity: Identity,
    lineage: Vec<LineageRow>,
    reach: Reachability,
    container: Container,
}
impl ReturnSource {
    async fn capture(resources: &Resources, delivery: &deliveries::Delivery) -> Result<Self, Error> {
        let corporation = infinity_service::corporation::load(&resources.db, delivery.character_id).await?
            .filter(|authority| authority.live).map_or(0, |authority| authority.corporation);
        // This is an internal goods return at the persisted delivery station,
        // not an assertion that the pilot is currently docked or online there.
        let identity = Identity { char_id: delivery.character_id, ship_id: None, corp_id: corporation,
            station_id: Some(delivery.station_id), system_id: resources.sde.map.station(delivery.station_id).and_then(|station| station.solar_system_id) };
        let endpoint = Endpoint { location: delivery.source_location, flag: delivery.source_flag };
        let reach = Reachability::capture(&identity, &resources.db, &resources.world, identity.system_id, &[endpoint]).await?;
        let lineage = items::deliveries::ancestry_many(&resources.db, &[delivery.source_location]).await?;
        let container = if delivery.source_location == delivery.station_id {
            Container::Hangar { station_id: delivery.station_id, owner_id: delivery.owner_id }
        } else { Container::Item(delivery.source_location) };
        Ok(Self { identity, lineage, reach, container })
    }
    async fn destination_in(&self, tx: &(impl Executor + ?Sized), resources: &Resources, row: &deliveries::Delivery, item: &Item, quantity: i64) -> Result<Destination, Error> {
        let fallback = Destination::owned(row.character_id, row.station_id, FLAG_HANGAR);
        let result: Result<Option<Destination>, CallError> = async {
            // Parent capture/locking is canonical; a changed/missing source is
            // simply no longer a valid return destination, not lost property.
            if items::deliveries::ancestry_many(tx, &[row.source_location]).await.map_err(infinity_service::call::db_err)? != self.lineage { return Ok(None); }
            let Some(destination) = movement::authority::authorize_destination(tx, &resources.sde, &self.identity,
                &self.reach, &self.container, Some(row.source_flag)).await? else { return Ok(None); };
            if destination.item_owner != row.owner_id || destination.location != row.source_location || destination.flag != row.source_flag { return Ok(None); }
            let ids: Vec<_> = self.lineage.iter().map(|line| line.ancestor.item_id).collect();
            if !items::reservations::reserved(tx, &ids).await.map_err(infinity_service::call::db_err)?.is_empty() { return Ok(None); }
            hold_storage::check_destination(tx, &resources.sde, destination.capacity_owner, destination.location, destination.flag,
                &[Addition { type_id: item.type_id, singleton: item.singleton, quantity }], Replaced::default(), CapacitySource::Current).await?;
            Ok(Some(destination))
        }.await;
        match result {
            Ok(destination) => Ok(destination.unwrap_or(fallback)),
            Err(CallError::User { .. }) => Ok(fallback),
            Err(error) => Err(error.into()),
        }
    }
}

/// The same production operation is available to the persisted restart fixture;
/// the scheduler owns retry and acknowledgement, not this domain transaction.
pub(crate) async fn settle(resources: &Resources, id: &str) -> Result<(), Error> {
    let Some(expected) = deliveries::get(&resources.db, id).await? else { return Ok(()); };
    if expected.status != "escrowed" { return Ok(()); }
    let project = projects::instances::get(&resources.db, &expected.project_id).await?.ok_or(Error::NotFound)?;
    let policy = Arc::new(Policy::prepare(resources, project, expected.type_id, expected.station_id)?);
    let returning = Arc::new(ReturnSource::capture(resources, &expected).await?);
    let expected = Arc::new(expected);
    let _market = infinity_economy::market::lock().await;
    resources.db.transaction::<_, _, Error, Outbox, _, _, _>(|tx, outbox| {
        let policy = Arc::clone(&policy); let returning = Arc::clone(&returning); let expected = Arc::clone(&expected);
        let resources = resources.clone();
        Box::pin(async move {
            infinity_storage::dao::lua_content::activations::lock_namespace(tx, &policy.project.namespace, false).await?;
            if !infinity_storage::dao::corporations::registry::lock_admission(tx, &[], &[policy.project.corporation_id, returning.identity.corp_id], &[expected.character_id]).await? { return Err(Error::Conflict); }
            let rows = projects::instances::lock_sorted(tx, &[expected.project_id.clone()]).await?;
            let project = rows.first().ok_or(Error::NotFound)?;
            policy.validate(project)?;
            let row = deliveries::lock(tx, &expected.id).await?.ok_or(Error::NotFound)?;
            if row.status != "escrowed" { return Ok(()); }
            if row != *expected { return Err(Error::Conflict); }
            let escrow_lineage = items::deliveries::ancestry_many(tx, &[row.escrow_item_id]).await?;
            let mut lineage = returning.lineage.clone(); lineage.extend(escrow_lineage);
            let requests = custody::custody_requests(&resources.sde, &[row.escrow_item_id], &lineage)?;
            let locks = custody::lock_items(tx, &resources.sde, &requests, &[]).await?;
            let item = load_items(tx, &resources.sde, ItemQuery::Id(row.escrow_item_id)).await?.pop().ok_or(Error::Conflict)?;
            if !locks.row(item.item_id).is_some_and(|locked| locked.matches_item_metadata(&item) && locked.jump_clone_id.is_none())
                || item.owner_id != row.owner_id || item.location_id != row.escrow_location || item.flag_id != FLAG_HANGAR
                || item.type_id != row.type_id || infinity_service::item_volume::stack_size(item.singleton, item.quantity) != row.requested { return Err(Error::Conflict); }
            let now = infinity_core::time::filetime_now();
            let participation = match participation::performance_in(tx, project, row.character_id, now).await {
                Ok(participant) => Some(participant),
                Err(Error::Forbidden | Error::Conflict | Error::Invalid) => None,
                Err(error) => return Err(error),
            };
            let personal = projects::participants::get(tx, &project.id, row.character_id).await?;
            let eligible = policy.matched && participation.is_some_and(|p| p.epoch == row.participation_epoch)
                && resources.sde.is_tradable(item.type_id)
                && infinity_service::soul_bound::transfer_allowed(tx, &[item.item_id], project.corporation_id).await?;
            let accepted = if eligible {
                policy.maximum(project, personal.as_ref().map_or(0, |p| p.progress), row.requested as u64).0 as i64
            } else { 0 };
            if accepted > 0 {
                physical::move_in(tx, &resources.sde, outbox, &item, accepted,
                    Destination::owned(project.corporation_id, row.station_id, FLAG_CAPSULEER_DELIVERIES)).await?;
                let remainder = personal.as_ref().map(|p| p.remainder.clone()).unwrap_or_default();
                rewards::accept_in(tx, outbox, project, row.character_id, project.progress + accepted as u64,
                    &remainder, &row.id, now).await?;
            }
            let returned = row.requested - accepted;
            if returned > 0 {
                let remaining = load_items(tx, &resources.sde, ItemQuery::Id(row.escrow_item_id)).await?.pop().ok_or(Error::Conflict)?;
                let destination = returning.destination_in(tx, &resources, &row, &remaining, returned).await?;
                physical::move_in(tx, &resources.sde, outbox, &remaining, returned, destination).await?;
            }
            if !deliveries::finish(tx, &row, accepted, now).await? { return Err(Error::Conflict); }
            super::notices::delivery_in(outbox, &row.id, row.character_id, accepted, returned)?;
            Ok(())
        })
    }, |(), outbox| std::future::ready({ crate::scheduler::wake(); outbox::dispatch_world((), outbox, &resources.world).map_err(Error::from) })).await
}
