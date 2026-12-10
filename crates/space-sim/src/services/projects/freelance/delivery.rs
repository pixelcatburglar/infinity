//! Station-only asynchronous freelance item delivery admission and authorized status reads.
//! Mirrors freelanceprojects/client/contributionmethods/itemdelivery/messenger.py and
//! jobboard/client/ui/dropbox.py: personal, non-singleton goods in its allowed source flags.
//! Custody, original source and scheduler identity persist in game.freelance_project_deliveries;
//! goods stay ordinary game.items. Upwell destinations are explicitly refused before mutation.
use std::{collections::BTreeMap, sync::Arc};
use infinity_service::{identity::Identity, items::load_items};
use infinity_storage::dao::{items::{self, loading::ItemQuery}, projects::{self, freelance::deliveries, ProjectRow}};
use crate::{db::outbox::{self, Outbox}, gateway::freelance_projects::model::{DeliveryDraft, DeliveryError, DeliveryLocation, DeliveryStatus, Id, QuantityCondition, Response}, lua::content::corporation_projects::{model::{Fact, Filter, Limit, Method}, policy}, scheduler};
use super::super::{Error, Resources, model};
pub(super) mod physical;
use physical::Physical;

/// Client inventorycommon.const.flagNone.
const FLAG_NONE: i32 = 0;
/// Client inventorycommon.const.flagUnlocked.
const FLAG_UNLOCKED: i32 = 64;
/// Client inventorycommon.const.flagDeliveries, distinct from corporation market deliveries.
const FLAG_DELIVERIES: i32 = 173;
/// jobboard/client/ui/dropbox.py ALL_ALLOWED_FLAGS and
/// inventorycommon/const.py cargoHoldsValidForDeliveryService.
const ALLOWED_SOURCE_FLAGS: &[i32] = {
    use infinity_core::consts::*;
    &[FLAG_CARGO, FLAG_SHIP_HANGAR, FLAG_SPECIALIZED_FUEL_BAY, FLAG_GENERAL_MINING_HOLD,
      FLAG_SPECIALIZED_MINERAL_HOLD, FLAG_SPECIALIZED_AMMO_HOLD, FLAG_SPECIALIZED_COMMAND_CENTER_HOLD,
      FLAG_SPECIALIZED_PLANETARY_COMMODITIES_HOLD, FLAG_SPECIAL_ASTEROID_HOLD, FLAG_SPECIALIZED_GAS_HOLD,
      FLAG_SPECIALIZED_ICE_HOLD, FLAG_QUAFE_BAY, FLAG_FLEET_HANGAR, FLAG_CORPSE_BAY, FLAG_BOOSTER_BAY,
      FLAG_SUBSYSTEM_BAY, FLAG_MOBILE_DEPOT_HOLD, FLAG_COLONY_RESOURCES_HOLD, FLAG_EXPEDITION_HOLD,
      FLAG_SPECIALIZED_FILAMENT_HOLD, FLAG_HANGAR, FLAG_DELIVERIES, FLAG_UNLOCKED, FLAG_NONE]
};

pub(super) struct Policy {
    pub project: ProjectRow,
    pub action_cap: Option<u64>,
    pub personal_cap: Option<u64>,
    pub matched: bool,
}
impl Policy {
    /// Only immutable stored configuration enters Lua, before any domain lock.
    pub(super) fn prepare(resources: &Resources, project: ProjectRow, type_id: i32, station: i64) -> Result<Self, Error> {
        let draft = model::draft(&project)?;
        let pin = resources.policies.resolve(&project.namespace, &project.version)?;
        let create = policy::prepare_existing(&pin, &draft)?;
        if !create.valid { return Err(Error::Unavailable); }
        let mut fact = Fact { method: Method::DeliverItem, fields: BTreeMap::from([
            (Filter::ItemType, vec![i64::from(type_id)]), (Filter::Facility, vec![station]),
        ]) };
        if let Some(group) = resources.sde.types.get(type_id).and_then(|item| item.group_id) {
            fact.fields.insert(Filter::ItemGroup, vec![i64::from(group)]);
        }
        let matched = draft.configuration.method == Method::DeliverItem && create.enabled
            && policy::prepare_match(&pin, &draft.configuration, &fact)?.matched;
        let personal_cap = match draft.participation { Some(Limit::Limited(value)) => Some(value), _ => None };
        Ok(Self { project, action_cap: create.per_action_cap, personal_cap, matched })
    }
    pub(super) fn validate(&self, current: &ProjectRow) -> Result<(), Error> {
        if current.draft != self.project.draft || current.version != self.project.version
            || current.namespace != self.project.namespace || current.corporation_id != self.project.corporation_id {
            return Err(Error::Conflict);
        }
        Ok(())
    }
    pub(super) fn maximum(&self, row: &ProjectRow, personal: u64, available: u64) -> (u64, QuantityCondition) {
        let mut result = (available, QuantityCondition::Contribution);
        for (limit, condition) in [
            (self.action_cap.unwrap_or(u64::MAX), QuantityCondition::Contribution),
            (self.personal_cap.unwrap_or(u64::MAX).saturating_sub(personal), QuantityCondition::Participant),
            (row.target.saturating_sub(row.progress), QuantityCondition::Project),
        ] {
            if limit < result.0 { result = (limit, condition); }
        }
        result
    }
}
fn refusal(error: DeliveryError) -> Response { Response::DeliveryError(error) }

pub(crate) async fn deliver(resources: &Resources, identity: &Identity, input: DeliveryDraft) -> Result<Response, Error> {
    let station = match input.delivery_location {
        Some(DeliveryLocation::Station(id)) if resources.sde.map.station(id).is_some() => id,
        Some(DeliveryLocation::Structure(_)) => return Ok(refusal(DeliveryError::LocationNotInFullPower)),
        _ => return Ok(refusal(DeliveryError::LocationDoesNotExist)),
    };
    if identity.char_id <= 0 || identity.station_id != Some(station) { return Ok(refusal(DeliveryError::CharacterNotDocked)); }
    let Some(item_id) = input.item.filter(|id| *id > 0) else { return Ok(refusal(DeliveryError::ItemNotFound)); };
    let Some(location) = input.item_location else { return Ok(refusal(DeliveryError::InvalidItemLocation)); };
    let Ok(flag) = i32::try_from(location.flag) else { return Ok(refusal(DeliveryError::InvalidItemLocation)); };
    let project_id = model::id_text(&input.project);
    let Some(project) = projects::instances::get(&resources.db, &project_id).await? else { return Ok(refusal(DeliveryError::ProjectNotFound)); };
    if projects::freelance::get(&resources.db, &project_id).await?.is_none() { return Ok(refusal(DeliveryError::ProjectNotFound)); }
    let Some(item) = load_items(&resources.db, &resources.sde, ItemQuery::Id(item_id)).await?.pop() else { return Ok(refusal(DeliveryError::ItemNotFound)); };
    if item.owner_id != identity.char_id { return Ok(refusal(DeliveryError::ItemNotOwned)); }
    if item.singleton || item.quantity < 1 { return Ok(refusal(DeliveryError::InvalidItemType)); }
    if item.location_id != location.item || item.flag_id != flag || !ALLOWED_SOURCE_FLAGS.contains(&flag) {
        return Ok(refusal(DeliveryError::InvalidItemLocation));
    }
    let plan = Arc::new(Policy::prepare(resources, project, item.type_id, station)?);
    let physical = Arc::new(Physical::capture(resources, identity, item, station).await?);
    let delivery_id = model::new_id()?;
    let identity = *identity;
    let quantity = i64::from(input.quantity);
    let _market = infinity_economy::market::lock().await;
    resources.db.transaction::<_, _, Error, Outbox, _, _, _>(|tx, outbox| {
        let plan = Arc::clone(&plan); let physical = Arc::clone(&physical);
        let project_id = project_id.clone(); let delivery_id = delivery_id.clone();
        let resources = resources.clone();
        Box::pin(async move {
            infinity_storage::dao::lua_content::activations::lock_namespace(tx, &plan.project.namespace, false).await?;
            if !infinity_storage::dao::corporations::registry::lock_admission(tx, &[], &[plan.project.corporation_id, identity.corp_id], &[identity.char_id]).await? { return Err(Error::Conflict); }
            let rows = projects::instances::lock_sorted(tx, &[project_id.clone()]).await?;
            let project = rows.first().ok_or(Error::NotFound)?;
            plan.validate(project)?;
            let now = infinity_core::time::filetime_now();
            let participant = match super::participation::performance_in(tx, project, identity.char_id, now).await {
                Ok(participant) => participant,
                Err(Error::Forbidden) => return Ok(refusal(DeliveryError::NotCommitted)),
                Err(Error::Conflict | Error::Invalid) => return Ok(refusal(DeliveryError::NotAllowed)),
                Err(other) => return Err(other),
            };
            if items::transfers::docked(tx, identity.char_id).await? != Some(station) { return Ok(refusal(DeliveryError::CharacterNotDocked)); }
            if !plan.matched { return Ok(refusal(DeliveryError::InvalidItemType)); }
            let personal = projects::participants::get(tx, &project_id, identity.char_id).await?.map_or(0, |p| p.progress);
            let locks = physical.lock_in(tx, &resources.sde).await?;
            if let Err(error) = physical.validate_in(tx, &resources, &identity, project.corporation_id, &locks).await {
                return match error {
                    Error::Forbidden => Ok(refusal(DeliveryError::NotAllowed)),
                    Error::Conflict => Ok(refusal(DeliveryError::InvalidItemLocation)),
                    other => Err(other),
                };
            }
            let available = infinity_service::item_volume::stack_size(physical.item.singleton, physical.item.quantity);
            let (maximum, condition) = plan.maximum(project, personal, available as u64);
            if quantity <= 0 || quantity as u64 > maximum {
                return Ok(refusal(DeliveryError::QuantityTooHigh { condition, max_quantity: maximum.min(u64::from(u32::MAX)) as u32 }));
            }
            let escrow_location = deliveries::allocate_location(tx).await?;
            let escrow_item_id = physical.escrow_in(tx, &resources, outbox, &locks, quantity, escrow_location).await?;
            let row = deliveries::Delivery {
                id: delivery_id.clone(), project_id, character_id: identity.char_id, owner_id: physical.item.owner_id,
                source_item_id: physical.item.item_id, source_location: physical.item.location_id, source_flag: physical.item.flag_id,
                station_id: station, escrow_location, escrow_item_id, type_id: physical.item.type_id,
                requested: quantity, accepted: 0, returned: 0, participation_epoch: participant.epoch,
                status: "escrowed".into(), created_at: now, settled_at: None,
            };
            if !deliveries::insert(tx, &row).await? { return Err(Error::Conflict); }
            scheduler::schedule(tx, &infinity_storage::jobs::Job {
                id: format!("{}:{delivery_id}", super::delivery_job::KIND), kind: super::delivery_job::KIND.into(),
                due_at: now, payload: serde_json::json!({"delivery":delivery_id}).to_string(),
            }).await?;
            Ok(Response::Escrowed(model::uuid(&row.id)?))
        })
    }, |value, outbox| std::future::ready({ scheduler::wake(); outbox::dispatch_world(value, outbox, &resources.world).map_err(Error::from) })).await
}

/// A guessed delivery UUID is not an authorization capability. Current managers
/// may inspect their corporation's real delivery, never another corporation's.
pub(crate) async fn status(resources: &Resources, identity: &Identity, id: &Id) -> Result<Response, Error> {
    let row = deliveries::get(&resources.db, &model::id_text(id)).await?.ok_or(Error::NotFound)?;
    if identity.char_id <= 0 { return Err(Error::Forbidden); }
    if row.character_id != identity.char_id {
        let project = projects::instances::get(&resources.db, &row.project_id).await?.ok_or(Error::NotFound)?;
        model::manager(&resources.db, identity.char_id, project.corporation_id).await?;
    }
    let status = match row.status.as_str() {
        "escrowed" => DeliveryStatus::Escrowed,
        "succeeded" => DeliveryStatus::Succeeded {
            quantity_delivered: u32::try_from(row.accepted).map_err(|_| Error::Invalid)?,
            quantity_returned: u32::try_from(row.returned).map_err(|_| Error::Invalid)?,
        },
        "failed" => DeliveryStatus::Failed,
        _ => return Err(Error::Unavailable),
    };
    Ok(Response::DeliveryStatus(status))
}
