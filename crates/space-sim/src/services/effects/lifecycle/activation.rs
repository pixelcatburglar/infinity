//! The shared activation constructor and deactivation path.
//! Effect resolution runs through `scripted_effect`, so a module presenting
//! warpDisruptSphere activates or stops the loaded script's projected effect
//! while notifications keep the requested effect. `super::super` paths reach
//! sibling modules inside `crate::services::effects` one level up.
//! Bank identity and heat admission share the membership-fence actor turn.
//! Effective activation facts are captured once after decloaking; deferred
//! refusals retain their original stage and dynamic checks stay asynchronous.
//! Defender launchers ignore a caller-supplied target, acquire their threat
//! inside the paid cycle and share tracked reactivation admission.
use super::{ActivationOwner, Cycle, Module, NativeCombatGeneration, stop_generation, subject,
    scripted_effect, MIN_MODULE_DURATION_MS, UE_TYPEID};
use super::super::behaviors::{Activation, on_activate};
use super::super::notify::ship_effect;
use super::super::online::OnlinePolicy;
use super::super::registry::EffectAttribute;
use super::super::{EffectKind, registry, unsupported};
use infinity_core::time::filetime_now;
use infinity_storage::dao::items::loading::ItemQuery;
use crate::db::Db;
use crate::db::outbox::Notification;
use infinity_sde::Sde;
use crate::services::combat::{state, ActiveModule, Ctx};
use crate::services::combat::targeting_charges::charge_key;
use infinity_dogma::Key;
use infinity_service::identity::Identity;
use infinity_service::items::load_items;
use infinity_service::call::{db_err, notify_error, user_error, CallError, CallResult};
use crate::space::{NotifyTx, World};
use infinity_core::consts::{dogma::ATTR_DISALLOW_REPEATING_ACTIVATION, dogma::EFFECT_ONLINE, dogma::EFFECT_USE_MISSILES, dogma::EFFECT_WARP_DISRUPT_SPHERE};
use infinity_core::messages;
use marshal::Value;
use std::sync::{Arc, atomic::{AtomicBool, Ordering}};
use tracing::info;

/// Existing server module duration fallback, in milliseconds.
const DEFAULT_MODULE_DURATION_MS: f64 = 1000.0;

/// Activate an effect through the shared lifecycle.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn activate(
    identity: &Identity, db: &Db, world: &Arc<World>, sde: &Arc<Sde>, space_system: Option<i64>,
    sender: NotifyTx, login_user: i64, item_id: i64, effect_name: &str, target: Option<i64>, repeat: i64,
    notify: impl FnMut(Notification) -> Result<(), CallError> + Send,
) -> CallResult {
    super::activate_inner(identity, db, world, sde, space_system, sender, login_user, item_id, effect_name, target, repeat, None, notify).await
}

pub(in crate::services::effects) enum Admission {
    Complete(Value),
    Cycle { cycle: Cycle, lock: crate::space::ship_locks::ShipGuard },
}

#[allow(clippy::too_many_arguments)]
pub(in crate::services::effects) async fn admit_activation(
    identity: &Identity, db: &Db, world: &Arc<World>, sde: &Arc<Sde>, space_system: Option<i64>,
    sender: NotifyTx, login_user: i64, mut item_id: i64, effect_name: &str, target: Option<i64>, repeat: i64,
    aim: Option<super::super::parameters::SuperWeaponAim>,
    bridge: Option<super::super::bridge::Admission>,
    notify: impl FnMut(Notification) -> Result<(), CallError> + Send,
) -> Result<Admission, CallError> {
    let Some(cx) = Ctx::from_identity(identity, db, world, space_system, sender.clone()) else { return Err(notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION)) };
    let ship = cx.ship_id;
    let source_membership = world.with(cx.system_id, move |s| s.combat_membership_generation(ship)).await.flatten();
    let module = load_items(db, sde, ItemQuery::Id(item_id)).await.map_err(db_err)?.into_iter().next()
        .ok_or_else(|| notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION))?;
    let mut matches = cx.world.sde().dogma.effects_by_name(effect_name);
    let Some(row) = matches.next() else { return Err(unsupported::refusal(None, effect_name, module.type_id)) };
    if matches.next().is_some() { return Err(CallError::Internal(anyhow::anyhow!("multiple effects named {effect_name}"))); }
    drop(matches);
    let id = row.effect_id;
    if id == infinity_core::consts::dogma::EFFECT_CLONE_RESPAWN_BAY {
        let content = crate::lua::content_policy("ship_clone_bays")?;
        if content.clone_bays().and_then(|policy| policy.recloner()).is_none() {
            return Err(unsupported::refusal(Some(id), effect_name, module.type_id));
        }
    }
    // The module's requested effect is what notifications and effect
    // membership present; a loaded script may resolve a different runner.
    let presented_effect = i64::from(id);
    // Online owns its own admission; never enter it while already holding S.
    if id != EFFECT_ONLINE as i32 && source_membership.is_none() {
        return Err(notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION));
    }
    let lock = if id != EFFECT_ONLINE as i32 { Some(world.lock_ship(cx.ship_id).await) } else { None };
    let resident = if let Some(expected) = source_membership.filter(|_| id != EFFECT_ONLINE as i32) {
        let ship = cx.ship_id;
        let requested = item_id;
        let grouped = matches!(registry::kind(sde, id), Some(EffectKind::Turret | EffectKind::Missile))
            && !(module.group_id == super::super::registry::GROUP_BUBBLE_PROBE_LAUNCHER && id == EFFECT_USE_MISSILES);
        let masters: Vec<_> = state().active.iter().filter(|(_, active)| active.char_id == cx.char_id && !active.forced_inactive)
            .map(|(&id, _)| id).collect();
        let observed = world.with(cx.system_id, move |s| {
            let membership = s.combat_membership_generation(ship);
            let facts = s.with_combat_fit(ship, move |fit, _, _| {
                let invalid = || notify_error(messages::combat::INVALID_MODULE);
                let bank = fit.bank_members(requested);
                let subjects = bank.as_ref().filter(|_| grouped).map(|bank| bank.iter().map(|&member| {
                    let type_id = fit.dogma.source_type(Key::Module(member));
                    let flag = fit.module_flag(member);
                    (member, type_id.zip(flag).filter(|(type_id, flag)| {
                        fit.dogma.module_state(member).is_some_and(|(online, _)| online)
                            && infinity_service::inventory::is_fitting_flag(*flag)
                            && super::has_effect(fit.dogma.sde().types.effects(*type_id), id)
                    }))
                }).collect::<Vec<_>>()).unwrap_or_default();
                let damage = if grouped {
                    bank.as_ref().ok_or_else(invalid).and_then(|bank|
                        bank.iter().try_for_each(|&member| super::super::heat::damage::validate(&fit.dogma, member)))
                } else { super::super::heat::damage::validate(&fit.dogma, requested) };
                let active = masters.into_iter().try_fold(Vec::new(), |mut active, master| {
                    if let Some(bank) = bank.as_ref().filter(|bank| bank.contains(&master)) {
                        active.extend(bank.iter().copied());
                    } else {
                        active.extend(fit.bank_members(master).ok_or_else(invalid)?);
                    }
                    Ok::<_, CallError>(active)
                }).map(|mut active| {
                    active.sort_unstable();
                    active.dedup();
                    active
                });
                (bank, subjects, damage, active)
            });
            (membership, facts)
        }).await;
        if observed.as_ref().and_then(|(membership, _)| *membership) != Some(expected) {
            return Err(notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION));
        }
        observed.and_then(|(_, facts)| facts)
    } else { None };
    let policy = OnlinePolicy::from_identity(identity, sender.clone())?;
    let (hull, module) = super::subject_core(db, sde, &policy, cx.ship_id, item_id, id, id != EFFECT_ONLINE as i32).await?;
    // Client dogma/effects/environment.py:65-69: a warpDisruptSphere request
    // resolves through the loaded script's projected effect. The loaded slot
    // is read once here only for that request and reused below for `other`;
    // every other kind reads the resolved master at the existing point.
    let scripted_charge = if id == EFFECT_WARP_DISRUPT_SPHERE {
        let (ship, system, module_item) = (cx.ship_id, cx.system_id, item_id);
        Some(cx.world.with(system, move |s| s.loaded_effective(ship, module_item)).await.flatten())
    } else { None };
    let probe_launcher = module.group_id == super::super::registry::GROUP_BUBBLE_PROBE_LAUNCHER && id == EFFECT_USE_MISSILES;
    let Some(mut effect) = scripted_effect(cx.world.sde(), id, scripted_charge.flatten().map(|(_, type_id, _, _)| type_id)) else {
        return Err(unsupported::refusal(Some(id), effect_name, module.type_id));
    };
    if probe_launcher { effect.kind = EffectKind::ProbeLaunch; }
    let kind = effect.kind;
    let tracked = super::super::active_cycle::tracked(sde, module.type_id, i64::from(id));
    let target = if matches!(kind, EffectKind::BurstJammer | EffectKind::CommandBurst { .. }) || tracked && kind == EffectKind::Missile || super::super::active_cycle::ship_mode(i64::from(id)) || super::super::cyno::effect(i64::from(id)) || super::super::bridge::effect(i64::from(id)) { None } else { target };
    let duration_bounded = super::super::active_cycle::duration_bounded(i64::from(id));
    if !registry::activation_in_scope(cx.world.sde(), module.type_id, kind) || !effect.manually_activatable() {
        return Err(unsupported::refusal(Some(id), effect_name, module.type_id));
    }
    if super::super::bridge::effect(i64::from(id)) {
        let admission = bridge.as_ref().ok_or_else(|| notify_error(messages::ship::JUMP_SOURCE_UNAVAILABLE))?;
        if !super::super::bridge::module_allowed(module.type_id, id) || !admission.authorized() {
            return Err(notify_error(messages::ship::JUMP_SOURCE_UNAVAILABLE));
        }
    }
    match kind {
        EffectKind::Hacking => {
            super::super::cloak::before_activate(&cx, item_id, kind).await?;
            return Ok(Admission::Complete(crate::services::hacking::start(identity, db, world, sde, space_system, sender, login_user, item_id, target, notify).await?));
        }
        EffectKind::Online => {
            super::super::cloak::before_activate(&cx, item_id, kind).await?;
            return Ok(Admission::Complete(super::super::online::set_online(identity, db, world, sde, sender, login_user, cx.ship_id, item_id, true, notify).await?));
        }
        EffectKind::Modifiers | EffectKind::Turret | EffectKind::Missile |
        EffectKind::LocalRepair { .. } | EffectKind::FueledLocalRepair { .. } |
        EffectKind::Propulsion | EffectKind::Mining | EffectKind::Projected { .. } | EffectKind::CapTransfer |
        EffectKind::Neutralizer | EffectKind::Nosferatu | EffectKind::CapBooster | EffectKind::RemoteRepair { .. } |
        EffectKind::Ecm | EffectKind::BurstJammer | EffectKind::SuperWeapon |
        EffectKind::Smartbomb | EffectKind::Vorton | EffectKind::Cloak |
        EffectKind::MicroJumpDrive | EffectKind::MicroJumpField | EffectKind::Salvage | EffectKind::Tractor |
        EffectKind::CargoScan | EffectKind::ShipScan | EffectKind::SurveyScan |
        EffectKind::AutoTarget | EffectKind::PassiveTarget | EffectKind::Bomb | EffectKind::Compression | EffectKind::Entosis | EffectKind::Interdiction | EffectKind::BreachControl | EffectKind::CommandBurst { .. } | EffectKind::ProbeLaunch => {}
    }
    let (bank, subjects, damage, active) = resident.ok_or_else(|| notify_error(messages::combat::INVALID_MODULE))?;
    let (ship, requested) = (cx.ship_id, item_id);
    let grouped = matches!(kind, EffectKind::Turret | EffectKind::Missile);
    // Report each captured refusal at its original admission stage.
    let bank = if grouped {
        bank.ok_or_else(|| notify_error(messages::combat::INVALID_MODULE))?
    } else { bank.unwrap_or_default() };
    let bank_items = if grouped {
        let others: Vec<_> = bank.iter().copied().filter(|&member| member != requested).collect();
        if others.is_empty() { Vec::new() } else { load_items(db, sde, ItemQuery::Ids(&others)).await.map_err(db_err)? }
    } else { Vec::new() };
    let member = |member: i64| {
        let physical = if member == requested { Some(&module) } else { bank_items.iter().find(|item| item.item_id == member) };
        let resident = subjects.iter().find(|(id, _)| *id == member).and_then(|(_, subject)| *subject);
        physical.filter(|item| resident == Some((item.type_id, item.flag_id))
            && super::valid_subject(&hull, item, policy.owner, ship, policy.active_ship, policy.station,
                sde.types.effects(item.type_id), id, true, true))
            .ok_or_else(|| notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION))
    };
    let module = if grouped {
        let master = member(bank[0])?;
        if bank[0] != item_id {
            item_id = bank[0];
            if !registry::activation_in_scope(cx.world.sde(), master.type_id, kind) {
                return Err(unsupported::refusal(Some(id), effect_name, master.type_id));
            }
        }
        master
    } else { &module };
    if super::super::active_cycle::ship_mode(i64::from(id)) { super::super::behaviors::ship_mode_admission(&cx).await?; }
    super::super::cloak::before_activate(&cx, item_id, kind).await?;
    if state().reloading.get(&item_id).is_some_and(|until| *until > filetime_now()) {
        return Err(user_error(messages::MSG_CANT_ACTIVATE_RELOADING_MODULE, vec![("moduleTypeID".into(), Value::tuple([Value::Int(UE_TYPEID), Value::Int(module.type_id as i64)]))]));
    }
    // Decloaking changes fitted active bits and incoming projections. Capture
    // effective values only after that publication, without reloading the fit.
    let capture_cx = cx.clone();
    let activation = Activation { effect: effect.clone(), module: Module { id: item_id, type_id: module.type_id, flag: module.flag_id }, target, aim };
    let (bank, damage, active, security, duration_ms, disallow_repeat, active_check, activation_check) = world.with(cx.system_id, move |s| s.with_combat_fit(ship, move |fit, _, _| {
        let master = activation.module.id;
        let security = super::security_class_check(fit.dogma.sde(), &fit.dogma, master, capture_cx.system_id);
        let duration = activation.effect.attribute(EffectAttribute::Duration).map(|a| fit.dogma.value(Key::Module(master), a))
            .unwrap_or(DEFAULT_MODULE_DURATION_MS).max(MIN_MODULE_DURATION_MS);
        let disallow_repeat = fit.dogma.value(Key::Module(master), ATTR_DISALLOW_REPEATING_ACTIVATION) > 0.0;
        let activating = if grouped { bank.as_slice() } else { std::slice::from_ref(&master) };
        let active_check = match &active {
            Ok(active) => super::super::fitting::validate_active(fit.dogma.sde(), &fit.dogma, active, activating),
            Err(_) => Ok(()),
        };
        let activation_check = on_activate(&capture_cx, fit, &activation);
        (bank, damage, active, security, duration, disallow_repeat, active_check, activation_check)
    })).await.flatten().ok_or_else(|| notify_error(messages::combat::INVALID_MODULE))?;
    security?;
    let festival = if super::super::festival::launcher_in_scope(cx.world.sde(), module.type_id) {
        let (ship, owner, system, module_ref) = (cx.ship_id, cx.char_id, cx.system_id, Module { id: item_id, type_id: module.type_id, flag: module.flag_id });
        let effect_ref = effect.clone();
        cx.world.with(system, move |s| super::super::festival::admit(s, ship, owner, &module_ref, &effect_ref)).await
            .ok_or_else(|| CallError::Internal(anyhow::anyhow!("system actor stopped")))??
    } else { None };
    if let Some((admission, _)) = festival {
        super::super::festival::bind(&mut effect, cx.world.sde(), admission)?;
    }
    if state().active.contains_key(&item_id) {
        return Ok(Admission::Complete(Value::None));
    }
    // The group fires together. A festival launcher is a singleton: a bank
    // that resolved any slave is malformed and is refused rather than paid.
    let mut modules = vec![Module { id: item_id, type_id: module.type_id, flag: module.flag_id }];
    if festival.is_none() && matches!(kind, EffectKind::Turret | EffectKind::Missile) {
        for slave in bank.iter().copied().skip(1) {
            let m = member(slave)?;
            modules.push(Module { id: m.item_id, type_id: m.type_id, flag: m.flag_id });
        }
    } else if festival.is_some() && bank.len() != 1 {
        if bank.is_empty() { return Err(notify_error(messages::combat::INVALID_MODULE)); }
        return Err(unsupported::refusal(Some(id), effect_name, module.type_id));
    }
    damage?;
    active?;
    active_check?;
    activation_check.await?;
    // Runtime cooldown: the check here is admission-only; the recheck inside
    // the registration critical section below is authoritative.
    if tracked { super::super::active_cycle::admission(&mut state(), item_id, module.type_id)?; }
    // Disruptive lances are one-shot even through dogmaIM. The other bounded
    // consumers honour effective disallowRepeatingActivation; ship modes keep
    // the generic repeat scheduler.
    let repeat = if super::super::bridge::effect(i64::from(id)) { 1 } else if id == infinity_core::consts::dogma::disruptive_lance::EFFECT_DEBUFF_LANCE || ((duration_bounded || tracked && kind == EffectKind::Missile || super::super::cyno::effect(i64::from(id)) || matches!(kind, EffectKind::ProbeLaunch | EffectKind::SuperWeapon)) && disallow_repeat) { 0 } else { repeat };
    let probes = if kind == EffectKind::ProbeLaunch {
        Some(crate::lua::content_policy(crate::lua::content::fields_deployables::NAMESPACE)
            .and_then(|pin| pin.fields_deployables().cloned().ok_or_else(|| CallError::Internal(anyhow::anyhow!("probe launch without pinned definitions"))))?)
    } else { None };
    let panic = if i64::from(id) == i64::from(infinity_core::consts::dogma::EFFECT_INDUSTRIAL_INVULNERABILITY) {
        let pin = crate::lua::content_policy(crate::lua::content::industrial_invulnerability::NAMESPACE)?;
        let definitions = pin.industrial_invulnerability().cloned()
            .ok_or_else(|| CallError::Internal(anyhow::anyhow!("industrial invulnerability without pinned definitions")))?;
        if !crate::lua::content::industrial_invulnerability::admissible(&definitions, cx.world.sde()) {
            return Err(CallError::Internal(anyhow::anyhow!("industrial invulnerability binding is not current")));
        }
        Some(definitions)
    } else { None };
    let mut illegal = false;
    if festival.is_none() && effect.has(registry::EffectFlag::Offensive) {
        let t = target.unwrap_or(0);
        let victim = cx.world.with(cx.system_id, move |s| s.ball(t).and_then(|b| b.char_id)).await.flatten();
        if let Some(victim_character) = victim {
            illegal = crate::services::crimewatch::classify(&cx.db, &cx.world, cx.system_id, cx.char_id, victim_character).await?;
        }
    }
    let required = cx.world.with(cx.system_id, {
        let effect_id = effect.id;
        let character = cx.char_id;
        let target = target.unwrap_or(0);
        move |s| crate::services::crimewatch::assistance::required_for_effect(s, character, target, effect_id, illegal)
    }).await.unwrap_or(None);
    if let Some(required) = required {
        let level = crate::services::crimewatch::safety::current(cx.char_id)
            .map_err(|refusal| crate::services::crimewatch::assistance::safety_error(cx.system_id, refusal))?;
        crate::services::crimewatch::safety::check(level, required)
            .map_err(|refusal| crate::services::crimewatch::assistance::safety_error(cx.system_id, refusal))?;
    }
    let (ship, system, module_item) = (cx.ship_id, cx.system_id, item_id);
    let loaded = match (festival.map(|(_, charge)| charge), scripted_charge) {
        (Some(charge), _) => Some((0, charge, 0, false)),
        (None, Some(loaded)) => loaded,
        (None, None) => cx.world.with(system, move |s| s.loaded_effective(ship, module_item)).await.flatten(),
    };
    let other = loaded.map(|(_, type_id, _, _)| charge_key(ship, module.flag_id, type_id));
    let stop = Arc::new(AtomicBool::new(false));
    {
        let mut st = state();
        if st.active.contains_key(&item_id) { return Ok(Admission::Complete(Value::None)); }
        if st.reloading.get(&item_id).is_some_and(|until| *until > filetime_now()) {
            return Err(user_error(messages::MSG_CANT_ACTIVATE_RELOADING_MODULE, vec![("moduleTypeID".into(), Value::tuple([Value::Int(UE_TYPEID), Value::Int(module.type_id as i64)]))]));
        }
        if tracked { super::super::active_cycle::admission(&mut st, item_id, module.type_id)?; }
        st.active.insert(item_id, ActiveModule { char_id: cx.char_id, stop: stop.clone(), forced_inactive: false });
        st.activation_generation.insert(item_id, stop.clone());
        if tracked { super::super::active_cycle::register(&mut st, item_id, cx.ship_id, presented_effect, &stop); }
    }
    cx.world.abort_safe_logoff(cx.char_id, if kind == EffectKind::Cloak {
        crate::space::safe_logoff::Reason::Cloak
    } else { crate::space::safe_logoff::Reason::Module });
    let ship = cx.ship_id;
    cx.world.post(cx.system_id, move |s| {
        s.drop_jump_cloak(ship);
        if matches!(kind, EffectKind::Cloak | EffectKind::MicroJumpDrive | EffectKind::MicroJumpField) {
            s.refresh_projection_target(ship);
        }
    });
    let combat_generations = if festival.is_some() { Vec::new() } else { modules.iter().map(|module| NativeCombatGeneration {
        module_id: module.id, generation: crate::space::targeting::next_generation(), sequence: 0,
    }).collect() };
    let owner = ActivationOwner { master: item_id, generation: stop.clone(), armed: true,
        combat_generations, pending_combat: None, world: Arc::downgrade(&cx.world), system: cx.system_id };
    if kind != EffectKind::Entosis && !tracked {
        ship_effect(&cx, item_id, presented_effect, target, other.clone(), true, filetime_now(), duration_ms, repeat);
    }
    info!(target: "infinity_server::services::effects::lifecycle::activation", user = login_user, "module {item_id} activated {effect_name} on {target:?} (x{}, {duration_ms:.0} ms, repeat {repeat})", modules.len());
    let mut inputs = super::super::parameters::CycleInputs::default();
    inputs.aim = aim;
    inputs.probes = probes;
    inputs.panic = panic;
    inputs.bridge = bridge;
    let cycle = Cycle { cx, modules, effect, target, repeat, stop, owner, started: filetime_now(), charge_type: None, cycles: 0, duration_ms, nominal_start: 0, other, repair_amount: 0.0, illegal, source_membership, target_type: None, inputs, presented_effect };
    Ok(Admission::Cycle { cycle, lock: lock.ok_or_else(|| CallError::Internal(anyhow::anyhow!("cycle admission without ship lock")))? })
}


/// Stop after the current cycle. `login_user` is read only by the online/offline info log.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn deactivate(
    identity: &Identity, db: &Db, world: &Arc<World>, sde: &Arc<Sde>, space_system: Option<i64>,
    sender: NotifyTx, login_user: i64, item_id: i64, effect_name: &str,
    notify: impl FnMut(Notification) -> Result<(), CallError> + Send,
) -> CallResult {
    let Some(cx) = Ctx::from_identity(identity, db, world, space_system, sender.clone()) else { return Err(notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION)) };
    let ship = cx.ship_id;
    let membership = world.with(cx.system_id, move |s| s.combat_membership_generation(ship)).await.flatten();
    let module = load_items(db, sde, ItemQuery::Id(item_id)).await.map_err(db_err)?.into_iter().next().ok_or_else(|| notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION))?;
    let name = effect_name;
    let mut rows = sde.dogma.effects_by_name(name);
    let Some(row) = rows.next() else { return Err(unsupported::refusal(None, name, module.type_id)) };
    if rows.next().is_some() { return Err(CallError::Internal(anyhow::anyhow!("multiple effects named {name}"))); }
    let id = row.effect_id;
    drop(rows);
    if id == EFFECT_ONLINE as i32 {
        return super::super::online::set_online(identity, db, world, sde, sender, login_user, cx.ship_id, item_id, false, notify).await;
    }
    let membership = membership.ok_or_else(|| notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION))?;
    let _ship = world.lock_ship(ship).await;
    if world.with(cx.system_id, move |s| s.combat_membership_generation(ship)).await.flatten() != Some(membership) {
        return Err(notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION));
    }
    let policy = OnlinePolicy::from_identity(identity, sender.clone())?;
    let module = subject(db, sde, &policy, cx.ship_id, item_id, id, false).await?;
    // Same scripted resolution as activation: a warpDisruptSphere request
    // stops the script's projected cycle; the slot is read only for it.
    let scripted_charge = if id == EFFECT_WARP_DISRUPT_SPHERE {
        let (ship, system, module_item) = (cx.ship_id, cx.system_id, item_id);
        Some(cx.world.with(system, move |s| s.loaded_effective(ship, module_item)).await.flatten())
    } else { None };
    let Some(kind) = scripted_effect(sde, id, scripted_charge.flatten().map(|(_, type_id, _, _)| type_id)).map(|effect| effect.kind) else {
        return Err(unsupported::refusal(Some(id), name, module.type_id));
    };
    if !sde.types.effects(module.type_id).iter().any(|effect| effect.effect_id == id)
        || !registry::activation_in_scope(sde, module.type_id, kind) {
        return Err(unsupported::refusal(Some(id), name, module.type_id));
    }
    // A live superweapon cannot be stopped early: the accepted firing's full
    // SDE duration owns the cooldown. Source death and forced offline cancel
    // the pulse generation instead and never reach this refusal.
    if kind == EffectKind::SuperWeapon
        && state().active.get(&item_id).is_some_and(|active| !active.stop.load(Ordering::Relaxed)) {
        return Err(notify_error(messages::super_weapon::UNAVAILABLE));
    }
    let generation = state().active.get(&item_id).map(|active| active.stop.clone());
    if let Some(stop) = generation {
        super::veto_recloner_generation(item_id, &stop);
        stop_generation(&stop);
    }
    if kind == EffectKind::Cloak {
        let generation = state().active.get(&item_id).map(|active| active.stop.clone());
        let ship = cx.ship_id;
        cx.world.post(cx.system_id, move |s| {
            if let Some(generation) = generation { s.stop_module_cloak(ship, item_id, &generation); }
        });
    }
    if matches!(kind, EffectKind::Projected { .. }) {
        let generation = state().active.get(&item_id).map(|active| active.stop.clone());
        cx.world.post(cx.system_id, move |s| {
            if generation.as_ref().is_some_and(|generation| state().active.get(&item_id).is_some_and(|active| Arc::ptr_eq(&active.stop, generation))) {
                s.remove_projection(crate::services::effects::projection::ProjectionSource::Module(item_id));
            }
        });
    }
    Ok(Value::None)
}
