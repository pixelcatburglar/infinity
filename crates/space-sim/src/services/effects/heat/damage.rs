//! Module heat injuries and burnout in the owning actor's resident Fit.
//! Damage probability follows the published overheating formula. Dirty module
//! condition rides the existing ship snapshot and business transaction gates.
//! The energizer retains its one accepted activation write; paste repair is
//! implemented in `paste.rs`.

use infinity_core::consts::{dogma::ATTR_HULL_DAMAGE, dogma::ATTR_STRUCTURE_HP, dogma::ATTR_LOW_SLOTS, dogma::ATTR_MED_SLOTS, dogma::ATTR_HI_SLOTS, dogma::ATTR_RIG_SLOTS, dogma::EFFECT_EMERGENCY_HULL_ENERGIZER, dogma::EFFECT_INDUSTRIAL_INVULNERABILITY, CATEGORY_MODULE, CATEGORY_SHIP};
use infinity_storage::dao::items::{dogma, loading::ItemQuery};
use crate::db::outbox::Outbox;
use infinity_core::messages;
use crate::services::{combat::{self, Ctx}, fit::{Fit}}; use infinity_service::call::{db_err, notify_error, CallError}; use infinity_service::items::load_items;
use infinity_dogma::Key;
use crate::services::effects::online::{self, OnlineChanged, OnlinePolicy};
use marshal::Value;

fn exhausted(hp: f64, damage: f64) -> bool {
    hp.is_finite() && hp > 0.0 && damage >= hp
}


fn injury(damage: f64, hp: f64, amount: f64, chance: f64, roll: f64) -> f64 {
    if !damage.is_finite() || damage < 0.0 || !hp.is_finite() || hp <= 0.0
        || !amount.is_finite() || amount <= 0.0 || exhausted(hp, damage) || !(roll < chance) {
        return damage;
    }
    (damage + amount).min(hp)
}

pub(crate) fn accumulate(
    sources: &[super::SourceSnapshot],
    damage: &mut [(i64, i32, Option<infinity_storage::dao::items::dogma::OverrideState>, f64, f64)],
    rolls: &[(i64, i64, f64)],
    total: usize,
) -> Result<(), CallError> {
    let mut online_count = damage.len();
    for source in sources {
        if !source.heat_damage.is_finite() || source.heat_damage <= 0.0 { continue; }
        for entry in &mut *damage {
            if super::rack_index(source.flag) != super::rack_index(entry.1) || exhausted(entry.4, entry.3) || !entry.4.is_finite() || entry.4 <= 0.0 || !entry.3.is_finite() || entry.3 < 0.0 { continue; }
            let chance = super::rack::damage_chance(source.heat, source.capacity, online_count, total, source.attenuation, source.flag, entry.1, true);
            let roll = rolls.iter().find(|(src, item, _)| *src == source.module && *item == entry.0).ok_or_else(stale)?.2;
            entry.3 = injury(entry.3, entry.4, source.heat_damage, chance, roll);
            if exhausted(entry.4, entry.3) { online_count -= 1; }
        }
    }
    Ok(())
}
pub(crate) fn burnt(fit: &infinity_dogma::Evaluator, module: i64) -> bool {
    exhausted(fit.value(Key::Module(module), ATTR_STRUCTURE_HP), fit.value(Key::Module(module), ATTR_HULL_DAMAGE))
}

pub(crate) fn validate(fit: &infinity_dogma::Evaluator, module: i64) -> Result<(), CallError> {
    if super::paste::repairing(module) { return Err(notify_error(messages::heat::BEING_REPAIRED)); }
    if burnt(fit, module) { Err(notify_error(messages::heat::BURNT_OUT)) } else { Ok(()) }
}

fn stale() -> CallError { CallError::Internal(anyhow::anyhow!("heat damage context changed")) }

pub(crate) fn candidates(fit: &Fit) -> (Vec<(i64, i32, Option<dogma::OverrideState>, f64, f64)>, usize) {
    let mut modules: Vec<_> = fit.dogma.fitted_modules().filter_map(|(module, _)| {
        let flag = fit.module_flag(module)?;
        (fit.dogma.module_state(module)?.0 && super::rack_index(flag).is_some()).then(|| {
            let damage = fit.dogma.value(Key::Module(module), ATTR_HULL_DAMAGE);
            (module, flag, Some(dogma::OverrideState { value: damage, cargo_unlimited: false }),
                damage, fit.dogma.value(Key::Module(module), ATTR_STRUCTURE_HP))
        })
    }).collect();
    modules.sort_unstable_by_key(|entry| entry.0);
    let slots = [ATTR_LOW_SLOTS, ATTR_MED_SLOTS, ATTR_HI_SLOTS, ATTR_RIG_SLOTS]
        .into_iter().map(|attr| fit.dogma.value(Key::Ship, attr)).sum::<f64>();
    (modules, if slots.is_finite() && slots > 0.0 { slots as usize } else { 0 })
}

pub(crate) fn rolls(sources: &[super::SourceSnapshot],
    modules: &[(i64, i32, Option<dogma::OverrideState>, f64, f64)],
) -> Vec<(i64, i64, f64)> {
    sources.iter().flat_map(|source| modules.iter().filter_map(move |entry|
        (super::rack_index(source.flag) == super::rack_index(entry.1))
            .then(|| (source.module, entry.0, crate::services::rand01())))).collect()
}

/// Apply every source in one completed cycle, with one captured roll per eligible pair.
pub(in crate::services::effects) async fn apply(cx: &Ctx, membership: Option<u64>, sources: Vec<super::SourceSnapshot>) -> Result<(), CallError> {
    if sources.is_empty() { return Ok(()); }
    let _gate = cx.world.lock_condition_snapshot(cx.system_id).await.map_err(db_err)?;
    let (ship, owner) = (cx.ship_id, cx.char_id);
    cx.world.with(cx.system_id, move |s| s.apply_module_heat(ship, owner, membership, sources))
        .await.ok_or_else(stale)?
}

pub(crate) fn notify_offline(s: &mut crate::space::System, ship: i64, owner: i64, module: i64) {
    use infinity_core::{consts::dogma::{ATTR_IS_ONLINE, EFFECT_ONLINE}, time::filetime_now};
    let now = filetime_now();
    let environment = super::super::environment::build(module, owner, ship, None, None, EFFECT_ONLINE);
    s.notify_pilot(owner, "OnGodmaShipEffect", super::super::notify::ship_effect_args(
        module, EFFECT_ONLINE, environment, false, now, -1.0, -1, now));
    let change = infinity_service::notifications::attribute_change(owner, Value::Int(module), ATTR_IS_ONLINE, Value::Int(0), Value::Int(1));
    s.notify_pilot(owner, "OnModuleAttributeChanges", vec![Value::list([change])]);
}

/// Shared by the periodic snapshot and the gate-held business settlement.
pub(crate) async fn checkpoint(
    ex: &(impl infinity_storage::Executor + ?Sized),
    captures: &[crate::space::combat::module_condition::Capture],
) -> Result<(), CallError> {
    let mut rows: Vec<_> = captures.iter().filter(|capture| capture.revision != 0).map(|capture| capture.row.clone()).collect();
    rows.sort_unstable_by_key(|row| row.module);
    rows.dedup_by_key(|row| row.module);
    let saved = dogma::module_condition::save(ex, &rows).await.map_err(db_err)?;
    if saved.len() != rows.len() { return Err(stale()); }
    for row in rows.iter().filter(|row| row.offline) {
        let master = combat::targeting_charges::master_for_member(ex, row.ship, row.module).await?;
        combat::banks::remove_member(ex, row.ship, row.module, master, true).await?;
    }
    Ok(())
}

/// The energizer's one pilot-initiated activation write: module damage becomes
/// exactly the module's captured effective hit points
/// (`eve/common/script/dogma/pythonEffects/emergencyHullEnergizer.py:22-24`).
/// This is not a recurring-cycle write: it runs once per accepted activation.
/// Uses Q -> S -> G, `lock_reload_ship` and subject/identity revalidation,
/// never offlines: the same Running activation keeps the burned module alive
/// until its accepted duration ends. A refused transaction emits no write.
pub(in crate::services::effects) async fn burn_for_activation(
    cx: &Ctx, module: i64, hp: f64, membership: Option<u64>, effect: i32, activation: &std::sync::Arc<std::sync::atomic::AtomicBool>,
) -> Result<(), CallError> {
    if !hp.is_finite() || hp <= 0.0 { return Err(stale()); }
    let ship = cx.ship_id;
    let owner = cx.char_id;
    let system = cx.system_id;
    let armed = combat::loaded::LoadedHolds::arm(&cx.world, &[(system, ship)], stale()).await?;
    let _ship = cx.world.lock_ship(ship).await;
    let mut holds = combat::loaded::LoadedHolds::lock(&cx.world, armed, stale()).await?;
    if membership.is_some_and(|expected| holds.membership(ship) != Some(expected)) {
        return Err(stale());
    }
    let settlement = holds.settlement();
    holds.may_execute();
    let policy = OnlinePolicy { owner, active_ship: Some(ship), station: None, notify: cx.notify.clone() };
    let sde = cx.world.sde().clone();
    let activation = activation.clone();
    let result = cx.db.transaction(
        |tx, outbox: &mut Outbox<OnlineChanged>| {
            let policy = policy.clone();
            let sde = sde.clone();
            let activation = activation.clone();
            let settlement = settlement.clone();
            Box::pin(async move {
                if !infinity_storage::dao::items::ship::lock_reload_ship(tx, ship).await.map_err(db_err)? { return Err(stale()); }
                settlement.settle_in(tx, outbox).await?;
                let hull = load_items(tx, &sde, ItemQuery::Id(ship)).await.map_err(db_err)?.into_iter().next().ok_or_else(stale)?;
                if hull.owner_id != owner || !hull.singleton || hull.category_id != i64::from(CATEGORY_SHIP) || hull.location_id != system { return Err(stale()); }
                let item = load_items(tx, &sde, ItemQuery::Id(module)).await.map_err(db_err)?.into_iter().next().ok_or_else(stale)?;
                if item.owner_id != owner || item.location_id != ship || !item.singleton
                    || item.category_id != i64::from(CATEGORY_MODULE)
                    || !infinity_service::inventory::is_fitting_flag(item.flag_id) { return Err(stale()); }
                if !matches!(effect, EFFECT_EMERGENCY_HULL_ENERGIZER | EFFECT_INDUSTRIAL_INVULNERABILITY)
                    || !super::super::lifecycle::has_effect(sde.types.effects(item.type_id), effect) { return Err(stale()); }
                if !infinity_storage::dao::items::dogma::online(tx, ship).await.map_err(db_err)?.iter().any(|entry| entry.item_id == module) { return Err(stale()); }
                {
                    let state = combat::state();
                    if !state.active.get(&module).is_some_and(|active| active.char_id == owner && std::sync::Arc::ptr_eq(&active.stop, &activation)) { return Err(stale()); }
                }
                let overrides = dogma::overrides_for(tx, &[module]).await.map_err(db_err)?;
                let old = overrides.iter().find(|v| v.item_id == module && v.attribute_id == ATTR_HULL_DAMAGE).map(|v| v.state());
                let damage = old.map(|state| state.value).unwrap_or(0.0);
                // An already-exhausted module was refused by the admission's
                // burnt validation; a racy change inside the lock is stale.
                if exhausted(hp, damage) { return Err(stale()); }
                if !dogma::set_override_if(tx, module, ATTR_HULL_DAMAGE, old, hp).await.map_err(db_err)? { return Err(stale()); }
                let attr = infinity_service::notifications::attribute_change(owner, Value::Int(module), ATTR_HULL_DAMAGE, Value::Float(hp), Value::Float(damage));
                outbox.notify_sender(policy.notify.clone(), "OnModuleAttributeChanges", vec![Value::list([attr])]);
                let fences = online::OnlineFences::single(system, ship, membership);
                // The damage-only committed patch updates the resident fit;
                // nothing reloads or rewrites the rest of the module node.
                if let Some((system, generation)) = fences.membership(ship) {
                    let patch = crate::services::fit::attributes::CommittedFitting::overridden_attributes(vec![(Key::Module(module), ATTR_HULL_DAMAGE, Some(hp))]);
                    outbox.operation(OnlineChanged::Fitting { system, ship, owner, generation, patch }.into());
                }
                Ok(())
            })
        },
        |value, outbox| async move { online::dispatch_changed_world(value, outbox, &cx.world) },
    ).await;
    holds.finish(&cx.db, &cx.world, result, &[]).await
}

#[cfg(all(test, feature = "tests-effects"))] mod tests;
