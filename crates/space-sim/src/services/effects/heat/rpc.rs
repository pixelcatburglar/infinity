//! Overload requests from dogmaIM; godma.py consumes rack results as module IDs.
//! Module identities and online status come from one ship item list and online
//! list; rack selection and bank guards share one resident Fit actor read.
//! Effects and attributes come from the SDE and Fit. Unsupported module
//! behaviors cannot be overloaded.
//! Manual requests own S through their actor publication; periodic heat
//! sampling and cycle-boundary overload changes remain actor-owned.
use crate::client::Client;
use infinity_core::consts::{dogma::ATTR_HULL_DAMAGE, dogma::ATTR_STRUCTURE_HP, dogma::ATTR_SKILL_LEVEL, FLAG_HANGAR};
use infinity_storage::dao::items::loading::{Item, ItemQuery};
use infinity_core::messages;
use crate::services::{combat}; use infinity_service::call::{db_err, notify_error, CallError, CallResult}; use infinity_service::items::load_items;
use infinity_dogma::Key;
use crate::services::effects::{lifecycle::{self, Module}, registry, unsupported};
use crate::services::effects::online::OnlinePolicy;
use infinity_service::identity::Identity;
use marshal::Value;
use std::collections::BTreeSet;

/// SDE dogma effect category overload.
pub(crate) const OVERLOAD_CATEGORY: i32 = 5;
/// SDE type Thermodynamics and requiredThermoDynamicsSkill attribute.
const THERMODYNAMICS: i32 = 28164;
const REQUIRED_THERMODYNAMICS: i32 = 1212;

fn arguments(args: &[Value], rack: bool) -> Option<(i64, Option<i32>)> {
    if args.len() != if rack { 1 } else { 2 } { return None; }
    let Value::Int(id) = args[0] else { return None };
    if id <= 0 { return None; }
    if rack { return Some((id, None)); }
    let Value::Int(effect) = args[1] else { return None };
    let effect = i32::try_from(effect).ok().filter(|id| *id > 0)?;
    Some((id, Some(effect)))
}

fn overload_effect(sde: &infinity_sde::Sde, item: &Item) -> Option<i32> {
    sde.types.effects(item.type_id).iter().find_map(|e| {
        sde.dogma.effect(e.effect_id).filter(|row| row.effect_category == Some(OVERLOAD_CATEGORY)).map(|_| e.effect_id)
    })
}

fn result_value(rack: bool, modules: &[(Module, i32)]) -> Value {
    if rack { Value::list(modules.iter().map(|(module, _)| Value::Int(module.id))) } else { Value::None }
}

fn supported(sde: &infinity_sde::Sde, item: &Item) -> bool {
    sde.types.effects(item.type_id).iter().any(|entry| {
        registry::resolve(sde, entry.effect_id)
            .is_some_and(|effect| effect.manually_activatable() && registry::activation_in_scope(sde, item.type_id, effect.kind)
                && sde.dogma.effect(entry.effect_id).is_some_and(|row| matches!(row.effect_category, Some(1 | 2))))
    })
}

fn check_start(sde: &infinity_sde::Sde, fit: &infinity_dogma::Evaluator, item: &Item, rack: usize) -> Result<(), CallError> {
    if !supported(sde, item) {
        return Err(unsupported::refusal(None, "overload", item.type_id));
    }
    let key = Key::Module(item.item_id);
    if fit.value(key, ATTR_HULL_DAMAGE) >= fit.value(key, ATTR_STRUCTURE_HP) {
        return Err(notify_error(messages::heat::BURNT_OUT));
    }
    if fit.value(Key::Skill(THERMODYNAMICS), ATTR_SKILL_LEVEL) < fit.value(key, REQUIRED_THERMODYNAMICS) {
        return Err(notify_error(messages::heat::THERMODYNAMICS_REQUIRED));
    }
    if fit.value(Key::Ship, super::CAPACITY[rack]) <= 0.0 {
        return Err(notify_error(messages::heat::INVALID_RACK));
    }
    Ok(())
}


pub(in crate::services) async fn handle(c: &mut Client, args: &[Value], rack: bool, start: bool) -> CallResult {
    let (anchor, requested) = arguments(args, rack).ok_or_else(|| notify_error(messages::heat::INVALID_OVERLOAD))?;
    let cx = combat::ctx(c).ok_or_else(|| notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION))?;
    let ship = cx.ship_id;
    let membership = cx.world.with(cx.system_id, move |s| s.combat_membership_generation(ship)).await.flatten()
        .ok_or_else(|| notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION))?;
    let _ship = cx.world.lock_ship(ship).await;
    if cx.world.with(cx.system_id, move |s| s.combat_membership_generation(ship)).await.flatten() != Some(membership) {
        return Err(notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION));
    }
    let hull = load_items(&c.db, &c.sde, ItemQuery::Id(cx.ship_id)).await.map_err(db_err)?.into_iter().next()
        .ok_or_else(|| notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION))?;
    let items: std::collections::BTreeMap<_, _> = load_items(&c.db, &c.sde, ItemQuery::LocationExceptFlag(cx.ship_id, FLAG_HANGAR))
        .await.map_err(db_err)?.into_iter().map(|item| (item.item_id, item)).collect();
    let anchor_item = items.get(&anchor).ok_or_else(|| notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION))?;
    let anchor_effect = overload_effect(&c.sde, anchor_item).filter(|id| requested.is_none_or(|requested| requested == *id))
        .ok_or_else(|| notify_error(messages::heat::INVALID_OVERLOAD))?;
    let policy = OnlinePolicy::from_identity(&Identity::from_session(&c.session), c.notify_tx.clone())?;
    let online: BTreeSet<_> = infinity_storage::dao::items::dogma::online(&c.db, cx.ship_id).await.map_err(db_err)?
        .into_iter().map(|row| row.item_id).collect();
    let valid = |item: &Item, effect| lifecycle::valid_subject(&hull, item, policy.owner, cx.ship_id,
        policy.active_ship, policy.station, c.sde.types.effects(item.type_id), effect, start, online.contains(&item.item_id));
    if !valid(anchor_item, anchor_effect) { return Err(notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION)); }
    let family = super::rack_index(anchor_item.flag_id).ok_or_else(|| notify_error(messages::heat::INVALID_RACK))?;
    let (ship, owner, sde) = (cx.ship_id, cx.char_id, c.sde.clone());
    let modules = cx.world.with(cx.system_id, move |s| s.with_combat_fit(ship, move |fit, _, _| {
        let anchor_item = &items[&anchor];
        if start { check_start(&sde, &fit.dogma, anchor_item, family)?; }
        let mut candidates = BTreeSet::from([anchor]);
        if rack {
            for item in items.values() {
                if item.owner_id != owner || !item.singleton || super::rack_index(item.flag_id) != Some(family)
                    || overload_effect(&sde, item).is_none() { continue; }
                if start && (!online.contains(&item.item_id) || check_start(&sde, &fit.dogma, item, family).is_err()) { continue; }
                candidates.insert(item.item_id);
            }
        }
        let mut selected = BTreeSet::new();
        for id in candidates {
            selected.extend(fit.bank_members(id).ok_or_else(|| notify_error(messages::combat::INVALID_MODULE))?);
        }
        let mut modules = Vec::with_capacity(selected.len());
        for id in selected {
            let item = items.get(&id).ok_or_else(|| notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION))?;
            let effect = overload_effect(&sde, item).ok_or_else(|| notify_error(messages::heat::INVALID_OVERLOAD))?;
            if !lifecycle::valid_subject(&hull, item, policy.owner, ship, policy.active_ship, policy.station,
                sde.types.effects(item.type_id), effect, start, online.contains(&id)) {
                return Err(notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION));
            }
            if super::rack_index(item.flag_id) != Some(family) { return Err(notify_error(messages::heat::INVALID_RACK)); }
            if start { check_start(&sde, &fit.dogma, item, family)?; }
            modules.push((Module { id, type_id: item.type_id, flag: item.flag_id }, effect));
        }
        Ok::<_, CallError>(modules)
    })).await.flatten().ok_or_else(|| notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION))??;
    let result = result_value(rack, &modules);
    super::request(&cx, modules, start).await?;
    Ok(result)
}

#[cfg(all(test, feature = "tests-effects"))] mod tests;
