//! Atomic ordinary and fusion creation for `dogma/dynamicItemSvc.py` and
//! `roguelikeDynamicItem/controllers.py`. Uses startup SDE mappings, inventory,
//! owned bases and raw factors in `game.dynamic_item_modifiers`. Draws are supplied
//! before transaction retries. All consumed stacks share custody, reservation,
//! pristine-life and binding checks. Deployed entities require World removal and
//! are unsupported; only reachable local inventory custody is accepted.
//! Ordinary creation explicitly refuses extra-input fusion rules.
use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;
use infinity_core::{consts::{dogma::ATTR_HULL_DAMAGE, CARGO_CONTAINER_GROUPS, CATEGORY_SHIP, CORP_HANGAR_DIVISIONS, FLAG_BOOSTER, FLAG_CARGO, FLAG_CORP_SAG1, FLAG_HANGAR, FLAG_IMPLANT, FLAG_PILOT, FLAG_SHIP_HANGAR, IX_LOCATION_ID, ROLE_HANGAR_CAN_TAKE_1}, messages::dynamic_items as msg};
use {infinity_storage::{dao::{self, items::{creation, dogma, loading::{Item, ItemQuery}}}, Executor}, crate::{db::outbox::Outbox, services::inventory}}; use infinity_service::call::{db_err, notify_error, CallError}; use infinity_service::items::load_items;
use infinity_dogma::base_attribute;
use infinity_sde::Sde;
use infinity_sde::dynamic_items::Mutation;
use infinity_core::time::filetime_now;
use marshal::Value;

/// Server policy: bound ancestry traversal to prevent cycles and pathological nesting.
const MAX_CUSTODY_DEPTH: usize = 32;

#[derive(Clone)]
pub(super) struct Context { pub character: i64, pub station: Option<i64>, pub ship: Option<i64>, pub system: Option<i64> }

pub(super) fn draws(sde: &Sde, mutator_type: i32, mut sample: impl FnMut() -> f64) -> Result<BTreeMap<i32, f64>, CallError> {
    let mutation = sde.dynamic_items.get(mutator_type).ok_or_else(|| notify_error(msg::INCOMPATIBLE))?;
    if mutation.is_fusion() { return Err(notify_error(msg::INCOMPATIBLE)); }
    Ok(mutation.attributes.keys().map(|&id| (id, sample())).collect())
}

pub(super) fn attributes(sde: &Sde, source_type: i32, mutation: &Mutation, draws: &BTreeMap<i32, f64>) -> Result<(BTreeMap<i32, f64>, BTreeMap<i32, f64>), CallError> {
    sampled_attributes(sde, source_type, mutation, draws, &[])
}

fn sampled_attributes(sde: &Sde, source_type: i32, mutation: &Mutation, draws: &BTreeMap<i32, f64>, guarantees: &[i32]) -> Result<(BTreeMap<i32, f64>, BTreeMap<i32, f64>), CallError> {
    let data = sde.types.get(source_type).ok_or_else(|| notify_error(msg::INVALID_DATA))?;
    let mut bases = super::effective::source_bases(sde, source_type);
    let mut factors = BTreeMap::new();
    if draws.len() != mutation.attributes.len() { return Err(notify_error(msg::CHANGED)); }
    for (&id, range) in &mutation.attributes {
        let draw = *draws.get(&id).ok_or_else(|| notify_error(msg::CHANGED))?;
        if !draw.is_finite() || !(0.0..=1.0).contains(&draw) { return Err(notify_error(msg::INVALID_DATA)); }
        let factor = if guarantees.contains(&id) {
            let lo = range.min.min(range.max);
            let hi = range.min.max(range.max);
            let (lo, hi) = if range.high_is_good { (lo.max(1.0), hi) } else { (lo, hi.min(1.0)) };
            lo + draw * (hi - lo)
        } else { range.min + draw * (range.max - range.min) };
        let base = base_attribute(Some(data), sde.dogma.attribute(id), id);
        let value = base * factor;
        if !factor.is_finite() || !value.is_finite() { return Err(notify_error(msg::INVALID_DATA)); }
        if !super::effective::condition(id) { bases.insert(id, value); }
        factors.insert(id, factor);
    }
    if bases.values().any(|v| !v.is_finite()) { return Err(notify_error(msg::INVALID_DATA)); }
    Ok((bases, factors))
}

async fn item(ex: &(impl Executor + ?Sized), sde: &Sde, id: i64) -> Result<Option<Item>, CallError> {
    Ok(load_items(ex, sde, ItemQuery::Id(id)).await.map_err(db_err)?.into_iter().next())
}

pub(super) async fn custody(ex: &(impl Executor + ?Sized), sde: &Sde, context: &Context, input: &Item) -> Result<(), CallError> {
    let mut current = input.clone();
    let mut seen = HashSet::new();
    for _ in 0..MAX_CUSTODY_DEPTH {
        if !seen.insert(current.item_id) { return Err(notify_error(msg::INACCESSIBLE)); }
        if current.owner_id != context.character || infinity_service::inventory::is_fitting_flag(current.flag_id) || matches!(current.flag_id, FLAG_SHIP_HANGAR | FLAG_PILOT | FLAG_IMPLANT | FLAG_BOOSTER) { return Err(notify_error(msg::INACCESSIBLE)); }
        let parent = current.location_id;
        if context.station == Some(parent) {
            return if current.flag_id == FLAG_HANGAR { Ok(()) } else { Err(notify_error(msg::INACCESSIBLE)) };
        }
        if context.system == Some(parent) { return Err(notify_error(msg::DEPLOYED)); }
        if context.ship == Some(parent) {
            let ship = item(ex, sde, parent).await?.ok_or_else(|| notify_error(msg::INACCESSIBLE))?;
            let root = if let Some(station) = context.station { ship.location_id == station && ship.flag_id == FLAG_HANGAR } else { context.system == Some(ship.location_id) };
            return if ship.owner_id == context.character && ship.category_id == i64::from(CATEGORY_SHIP) && ship.singleton && root { Ok(()) } else { Err(notify_error(msg::INACCESSIBLE)) };
        }
        if let Some(corp) = dao::offices::owner(ex, parent).await.map_err(db_err)? {
            let station = context.station.ok_or_else(|| notify_error(msg::OFFICE))?;
            let division = current.flag_id.checked_sub(FLAG_CORP_SAG1).filter(|division| (0..CORP_HANGAR_DIVISIONS).contains(division)).ok_or_else(|| notify_error(msg::OFFICE))?;
            if dao::offices::active_at(ex, corp, station, infinity_core::time::filetime_now()).await.map_err(db_err)?
                .is_none_or(|lease| lease.office_id != parent)
                || !infinity_service::corporation::has_at(ex, context.character, corp, station, ROLE_HANGAR_CAN_TAKE_1 << division).await? { return Err(notify_error(msg::OFFICE)); }
            return Ok(());
        }
        let container = item(ex, sde, parent).await?.ok_or_else(|| notify_error(msg::INACCESSIBLE))?;
        if current.flag_id != FLAG_HANGAR && current.flag_id != FLAG_CARGO { return Err(notify_error(msg::INACCESSIBLE)); }
        if container.owner_id != context.character || !i32::try_from(container.group_id).ok().is_some_and(|g| CARGO_CONTAINER_GROUPS.contains(&g)) || !container.singleton { return Err(notify_error(msg::INACCESSIBLE)); }
        current = container;
    }
    Err(notify_error(msg::INACCESSIBLE))
}

pub(super) async fn create(ex: &(impl Executor + ?Sized), sde: &Arc<Sde>, outbox: &mut Outbox, context: &Context, expected_mutator: &Item, expected_source: &Item, draws: &BTreeMap<i32, f64>) -> Result<i64, CallError> {
    let mutation = sde.dynamic_items.get(expected_mutator.type_id).ok_or_else(|| notify_error(msg::INCOMPATIBLE))?;
    if mutation.is_fusion() { return Err(notify_error(msg::INCOMPATIBLE)); }
    create_inputs(ex, sde, outbox, context, expected_mutator, expected_source, &[], draws, &[]).await
}

pub(super) async fn create_inputs(ex: &(impl Executor + ?Sized), sde: &Arc<Sde>, outbox: &mut Outbox, context: &Context, expected_mutator: &Item, expected_source: &Item, slots: &[Item], draws: &BTreeMap<i32, f64>, guarantees: &[i32]) -> Result<i64, CallError> {
    let mutator_id = expected_mutator.item_id;
    let source_id = expected_source.item_id;
    if mutator_id == source_id || context.character <= 0 || slots.iter().any(|item| item.item_id == source_id || item.item_id == mutator_id) { return Err(notify_error(msg::INVALID_ARGUMENT)); }
    let mut expected = BTreeMap::from([(source_id, expected_source.clone()), (mutator_id, expected_mutator.clone())]);
    let mut required = BTreeMap::from([(source_id, 1), (mutator_id, 1)]);
    for slot in slots {
        expected.entry(slot.item_id).or_insert_with(|| slot.clone());
        *required.entry(slot.item_id).or_insert(0) += 1;
    }
    let expected: Vec<_> = expected.into_values().collect();
    let inputs = super::shared::lock_inputs(ex, sde, context, &expected).await?;
    let source = inputs.iter().find(|item| item.item_id == source_id).ok_or_else(|| notify_error(msg::INVALID_ITEMS))?;
    let mutator = inputs.iter().find(|item| item.item_id == mutator_id).ok_or_else(|| notify_error(msg::INVALID_ITEMS))?;
    if !source.singleton || source.quantity != 1 { return Err(notify_error(msg::INVALID_ITEMS)); }
    if dogma::overrides(ex, source_id).await.map_err(db_err)?.iter().any(|a| a.attribute_id == ATTR_HULL_DAMAGE && a.value > 0.0) { return Err(notify_error(msg::DAMAGED)); }
    let mutation = sde.dynamic_items.get(mutator.type_id).ok_or_else(|| notify_error(msg::INCOMPATIBLE))?;
    let result_type = mutation.result_type(source.type_id).ok_or_else(|| notify_error(msg::INCOMPATIBLE))?;
    let (bases, factors) = if mutation.is_fusion() { sampled_attributes(sde, source.type_id, mutation, draws, guarantees)? } else { attributes(sde, source.type_id, mutation, draws)? };
    let consumed: Vec<_> = required.keys().copied().collect();
    let binding_owner = infinity_service::soul_bound::inheritance(ex, &consumed, context.character).await?;
    let mut parents = BTreeMap::new();
    for input in &inputs {
        let lineage = dao::items::deliveries::ancestry(ex, input.location_id).await.map_err(db_err)?;
        if let Some(row) = lineage.iter().find(|row| row.item_id == input.location_id)
            .filter(|row| infinity_service::items::custody::is_ordinary_container(sde, row.type_id)) {
            parents.insert(input.location_id, row.owner_id);
        }
    }
    for (location, owner) in parents {
        let mut replaced = Vec::new();
        let mut additions = Vec::new();
        for input in inputs.iter().filter(|item| item.location_id == location) {
            replaced.push(input.item_id);
            let remaining = input.quantity - required[&input.item_id];
            if remaining < 0 { return Err(notify_error(msg::INVALID_ITEMS)); }
            if remaining > 0 { additions.push(inventory::hold_storage::Addition { type_id: input.type_id, singleton: input.singleton, quantity: remaining }); }
        }
        if mutator.location_id == location { additions.push(inventory::hold_storage::Addition { type_id: result_type, singleton: true, quantity: 1 }); }
        inventory::hold_storage::check_destination(ex, sde, owner, location, FLAG_CARGO, &additions,
            inventory::hold_storage::Replaced { items: &replaced, reloads: &[] }, inventory::hold_storage::CapacitySource::Current).await?;
    }
    super::shared::consume(ex, sde, outbox, &inputs, &required).await?;
    let result = creation::rookie_ship(ex, result_type, context.character, mutator.location_id, mutator.flag_id).await.map_err(db_err)?;
    super::shared::bind(ex, outbox, result, binding_owner).await?;
    for (&id, &value) in &bases {
        if !dogma::set_override(ex, result, id, value).await.map_err(db_err)? { return Err(notify_error(msg::CHANGED)); }
    }
    let metadata = dao::dynamic_items::MutationMetadata { item_id: result, source_item_id: source_id, mutator_item_id: mutator_id, source_type_id: source.type_id, mutator_type_id: mutator.type_id, result_type_id: result_type, creator_id: context.character, created_at: filetime_now(), modifiers: factors, mutation_disabled: false };
    dao::dynamic_items::insert(ex, &metadata).await.map_err(db_err)?;
    infinity_service::items::notify_item_change(ex, sde, outbox, result, vec![(IX_LOCATION_ID, Value::Int(0))]).await?;
    Ok(result)
}
