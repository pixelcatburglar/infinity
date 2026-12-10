//! Deferred module cycle admission, resource consumption and start.
//! Uses the same dogma and actor-owned activation state as the lifecycle;
//! cycles are transient and are not resumed after restart.
use super::*;
use crate::services::effects::fx::weapon_fx;
use crate::services::effects::{aoe, capacitor, ecm, entosis, fuel, heat};
use crate::services::effects::behaviors::on_cycle_start;
use infinity_core::time::filetime_now;
use crate::services::combat::groups_health::drain_capacitor;
use crate::services::combat::targeting_charges::charge_key;
use crate::space::system::presentation::FxRetention;

/// Prepayment safety gate: area members, including an empty Burst selection,
/// are classified once here and frozen. A targeted action reuses its activation
/// classification. An offensive neutralizer or nosferatu aimed at an owned drone
/// replaces that hint with the drone owner's classification before debit, then
/// the existing admission check consumes it. Assistance uses the shared owner
/// and flag rule. The gate runs before capacitor, fuel, ammunition or payload.
async fn prepayment_gate(cx: &Ctx, cycle: &mut Cycle) -> Result<(), CallError> {
    let character = cx.char_id;
    let effect_id = cycle.effect.id;
    let mut selected: Vec<(i64, Option<i64>, Option<u64>, bool)> =
        cycle.inputs.members.iter().flat_map(|member| member.selected.iter().copied()).collect();
    if !selected.is_empty() || cycle.effect.kind == EffectKind::BurstJammer {
        for entry in &mut selected {
            entry.3 = match entry.1.filter(|pilot| *pilot > 0 && *pilot != character) {
                Some(victim) => crate::services::crimewatch::classify(&cx.db, &cx.world, cx.system_id, character, victim).await?,
                None => false,
            };
        }
        let admitted = cx.world.with(cx.system_id, {
            let selected = selected.clone();
            move |s| crate::services::crimewatch::assistance::selected_union(s, character, effect_id, &selected)
        }).await.unwrap_or(Err(crate::space::combat_facts::Refusal::Invalid));
        admitted.map_err(|refusal| crate::services::crimewatch::assistance::safety_error(cx.system_id, refusal))?;
        let mut index = 0usize;
        for member in &mut cycle.inputs.members {
            for slot in &mut member.selected {
                if index < selected.len() {
                    slot.3 = selected[index].3;
                    index += 1;
                }
            }
        }
        return Ok(());
    }
    let target = cycle.target;
    // Admitted self modes have no external victim, even when their metadata
    // is offensive. Their source is revalidated before this gate; they are
    // not delayed untargeted range weapons requiring a future-victim proof.
    if target.is_none() && super::super::active_cycle::ship_mode(effect_id) { return Ok(()); }
    if cycle.effect.has(super::registry::EffectFlag::Offensive)
        && matches!(cycle.effect.kind, EffectKind::Neutralizer | EffectKind::Nosferatu) {
        if let Some(target_id) = target {
            let owner = cx.world.with(cx.system_id, move |s| {
                s.drone(target_id).filter(|drone| drone.owner() > 0
                    && drone.owner() != infinity_core::consts::OWNER_UNOWNED).map(|drone| drone.owner())
            }).await.flatten().filter(|owner| *owner != character);
            if let Some(victim) = owner {
                cycle.illegal = crate::services::crimewatch::classify(
                    &cx.db, &cx.world, cx.system_id, character, victim).await?;
            }
        }
    }
    let illegal = cycle.illegal;
    let required = cx.world.with(cx.system_id, move |s| {
        crate::services::crimewatch::assistance::required_for_admission(s, character, target, effect_id, illegal)
    }).await.unwrap_or(Err(crate::space::combat_facts::Refusal::Invalid))
        .map_err(|refusal| crate::services::crimewatch::assistance::safety_error(cx.system_id, refusal))?;
    if let Some(required) = required {
        let level = crate::services::crimewatch::safety::current(character)
            .map_err(|refusal| crate::services::crimewatch::assistance::safety_error(cx.system_id, refusal))?;
        crate::services::crimewatch::safety::check(level, required)
            .map_err(|refusal| crate::services::crimewatch::assistance::safety_error(cx.system_id, refusal))?;
    }
    Ok(())
}
/// Before capacitor, fuel or ammunition, turret and missile members and
/// offensive projected, neutralizer, nosferatu and targeted ECM members each
/// enqueue one canonical worker. Burst with no owner yet prepares one shared
/// source and its original-victim slots, and queues no source worker; an owner
/// already on that member is left in place. Booster, transfer, repair and every
/// other kind return without an owner. A grouped turret still uses the bank
/// producer. A failed send or a missing member refuses the cycle before cost.
async fn reserve_cycle_owners(cx: &Ctx, cycle: &mut Cycle) -> Result<(), CallError> {
    let kind = cycle.effect.kind;
    let offensive = cycle.effect.has(super::registry::EffectFlag::Offensive);
    if kind == EffectKind::BurstJammer {
        if cycle.modules.len() != 1 || cycle.inputs.members.len() != 1
            || cycle.inputs.members[0].module != cycle.modules[0].id {
            return Err(CallError::Internal(anyhow::anyhow!(
                "burst cycle captured without its master member")));
        }
        if cycle.inputs.members[0].pre_cost.is_some() { return Ok(()); }
        let module_id = cycle.modules[0].id;
        let selected = std::mem::take(&mut cycle.inputs.members[0].selected);
        let Some(attempt) = super::combat_source::prepare_combat_source(cycle, module_id, None).await? else {
            cycle.inputs.members[0].selected = selected;
            return Err(CallError::Internal(anyhow::anyhow!("activation lost")));
        };
        let (ship, character, membership, module, effect, activation, revision) = (
            cx.ship_id, cx.char_id, cycle.source_membership, cycle.modules[0].clone(),
            cycle.presented_effect, cycle.stop.clone(),
            cycle.inputs.frame.as_ref().and_then(|frame| match &frame.packet {
                super::parameters::MasterPacket::Ecm(inputs) => inputs.projection_revision,
                _ => None,
            }),
        );
        let (selected, attempt) = aoe::reserve_selected_offenses(
            &cx.world, cx.system_id, selected, attempt, ship, character, membership, module, effect, activation, revision).await?;
        cycle.inputs.members[0].selected = selected;
        cycle.inputs.members[0].pre_cost = Some(attempt);
        return Ok(());
    }
    let owed = matches!(kind, EffectKind::Turret | EffectKind::Missile)
        || (offensive && matches!(kind, EffectKind::Projected { .. }
            | EffectKind::Neutralizer | EffectKind::Nosferatu | EffectKind::Ecm));
    if !owed { return Ok(()); }
    if cycle.inputs.members.len() != cycle.modules.len() {
        return Err(CallError::Internal(anyhow::anyhow!(
            "weapon cycle captured without member inputs")));
    }
    let weapon_family = matches!(kind, EffectKind::Turret | EffectKind::Missile | EffectKind::Projected { .. });
    for index in 0..cycle.modules.len() {
        if cycle.inputs.members[index].pre_cost.is_some() { continue; }
        let module_id = cycle.modules[index].id;
        let weapon_type = weapon_family.then_some(cycle.modules[index].type_id);
        let banked = matches!(kind, EffectKind::Turret) && cycle.modules.len() > 1;
        let prepared = if banked {
            super::combat_source::prepare_turret_member(cycle, module_id, true).await?
        } else {
            super::combat_source::prepare_combat_source(cycle, module_id, weapon_type).await?
        };
        let Some(attempt) = prepared else {
            return Err(CallError::Internal(anyhow::anyhow!("activation lost")));
        };
        let attempt = attempt.enqueue_canonical(&cx.world).await?;
        cycle.inputs.members[index].pre_cost = Some(attempt);
    }
    Ok(())
}

/// Completes one admitted cycle and returns its context, owner and tracked
/// deadline. The ordinary scheduler posts that deadline; a caller retaining
/// the owner does not.
async fn begin_cycle(mut cycle: Cycle) -> Option<(Ctx, Cycle, Option<i64>)> {
    let cx = cycle.cx.clone();
    let master = cycle.modules[0].id;
    let mut public = None;
    let mut check_target = false;
    let result = async {
        let resource_kind = charge_kind(cycle.effect.id, cycle.effect.kind);
        if charge_sensitive(resource_kind) && cycle.modules.iter().any(|m| state().reloading.get(&m.id).is_some_and(|until| *until > filetime_now())) {
            return Err("module reloading");
        }
        let charge = if charge_sensitive(resource_kind) {
            let (ship, module) = (cx.ship_id, cycle.modules[0].id);
            let (effective, empty) = cx.world.with(cx.system_id, move |s| {
                (s.loaded_effective(ship, module), s.loaded_empty_proof(ship, module))
            }).await.unwrap_or((None, false));
            // A pending reload, or a slot an open business transaction still
            // owns, is the race the durable pending query used to refuse.
            if effective.map_or(!empty, |view| view.3) { return Err("module reloading"); }
            effective.and_then(|view| (view.2 > 0).then_some((view.1, view.2)))
        } else { None };
        let Some(frame) = cycle.inputs.frame.as_ref() else { return Err("cycle inputs uncaptured") };
        let (master_charge_type, duration_ms, discharge, capacitor) =
            (frame.master_charge_type, frame.duration_ms, frame.discharge, frame.capacitor);
        if charge_sensitive(resource_kind) && charge.map(|(kind, _)| kind) != master_charge_type {
            return Err("charge changed since fit snapshot");
        }
        if needs_charge(cycle.effect.kind) && charge.is_none() { return Err("out of charges"); }
        let charged = charge.is_some();
        if charge_sensitive(resource_kind) { cycle.charge_type = charge.map(|(kind, _)| kind); }
        if charge_sensitive(resource_kind) {
            cycle.other = charge.map(|(kind, _)| charge_key(cx.ship_id, cycle.modules[0].flag, kind));
        }
        cycle.duration_ms = duration_ms;
        if cycle.effect.kind != EffectKind::Entosis { cycle.duration_ms = cycle.duration_ms.max(MIN_MODULE_DURATION_MS); }
        let entosis_proof = if cycle.effect.kind == EffectKind::Entosis {
            let Some(parameters::MasterPacket::Entosis(inputs)) = cycle.inputs.frame.as_ref().map(|frame| &frame.packet) else {
                return Err("cycle inputs uncaptured");
            };
            Some(entosis::prepare(&cx, inputs, &cycle).await.map_err(|_| "Entosis admission refused")?)
        } else { None };
        if matches!(cycle.effect.kind, EffectKind::CapTransfer | EffectKind::Neutralizer | EffectKind::Nosferatu)
            && capacitor::target_distance(&cx, cycle.target).await.is_err() {
            check_target = true;
            return Err("target lost");
        }
        if matches!(cycle.effect.kind, EffectKind::Ecm | EffectKind::BurstJammer) && ecm::validate_cycle(&cx, &cycle).await.is_err() { check_target = true; return Err("target lost"); }
        // A mode revalidates the shared source authority before any debit,
        // including later cycles: a stale generation, owner, membership,
        // online bit or effect never spends capacitor or fuel.
        if super::super::active_cycle::ship_mode(cycle.effect.id) {
            let admitted = cycle.source_membership;
            let (ship, character, module, effect, generation) = (cx.ship_id, cx.char_id, cycle.modules[0].clone(), cycle.presented_effect, cycle.stop.clone());
            let current = cx.world.with(cx.system_id, move |s| admitted.is_some_and(|membership|
                super::super::active_cycle::mode_source_current(s, ship, character, membership, &module, effect, &generation))).await.unwrap_or(false);
            if !current { return Err("source lost"); }
        }
        if matches!(cycle.effect.kind, EffectKind::CommandBurst { family: super::super::command_burst::CommandBurstFamily::Phenomena })
            && !cycle_subject_valid(&cycle).await {
            return Err("source lost");
        }
        if super::super::cyno::effect(cycle.effect.id) {
            if let Err(error) = super::super::cyno::prepayment(&cycle).await {
                report_cycle_error(&cx, master, "admission", error);
                return Err("cynosural source unavailable");
            }
        }
        if super::super::bridge::effect(cycle.effect.id) {
            if let Err(error) = super::super::bridge::prepayment(&cycle).await {
                report_cycle_error(&cx, master, "admission", error);
                return Err("bridge source unavailable");
            }
        }
        if cycle.effect.id == i64::from(infinity_core::consts::dogma::disruptive_lance::EFFECT_DEBUFF_LANCE)
            && !super::super::super_weapon::disruptive::source_ready(&cx, master).await {
            return Err("required siege no longer running");
        }
        if let Err(error) = prepayment_gate(&cx, &mut cycle).await {
            if let CallError::User { msg, dict } = error {
                cx.notify("OnRemoteMessage", vec![Value::str(msg), Value::Dict(dict.into_iter().map(|(key, value)| (Value::str(key), value)).collect())]);
            }
            check_target = true;
            return Err("safety refused");
        }
        if let Err(error) = reserve_cycle_owners(&cx, &mut cycle).await {
            for member in &mut cycle.inputs.members { member.pre_cost = None; }
            if crate::services::combat::capacity::is_refusal(&error) {
                if let CallError::User { msg, dict } = error {
                    cx.notify("OnRemoteMessage", vec![Value::str(msg), Value::Dict(dict.into_iter().map(|(key, value)| (Value::str(key), value)).collect())]);
                }
                return Err("capacity refused");
            }
            check_target = true;
            return Err("activation lost");
        }
        let need = cycle_discharge(resource_kind, charged, discharge);
        if !drain_capacitor(&cx, capacitor.0, capacitor.1, need) {
            cx.notify("OnEffectMessage", vec![Value::str("NotEnoughCharge"), Value::Dict(vec![])]);
            public = Some(ModuleCycleOutcome::OutOfCapacitor);
            return Err("out of capacitor");
        }
        let (ship, character, target, generation) = (cx.ship_id, cx.char_id, cycle.target, cycle.stop.clone());
        let valid = cx.world.with(cx.system_id, move |s| {
            !generation.load(Ordering::Relaxed)
                && s.ball(ship).is_some_and(|ball| ball.char_id == Some(character))
                && target.is_none_or(|id| s.contains(id))
                && state().active.get(&master).is_some_and(|active| Arc::ptr_eq(&active.stop, &generation))
        }).await.unwrap_or(false);
        if !valid {
            check_target = true;
            if let Err(error) = refund_refused_charge(&cx, need).await {
                warn!(target: "infinity_server::services::effects::lifecycle::begin", "module {master} capacitor refund failed: {}", match error { CallError::Internal(e) => format!("{e:#}"), CallError::User { msg, .. } => msg });
            }
            return Err("source or target lost");
        }
        let requirements = match std::mem::replace(&mut cycle.inputs.fuel, Ok(Vec::new())) {
            Ok(requirements) => requirements,
            Err(error) => {
                if let Err(refund) = refund_refused_charge(&cx, need).await {
                    warn!(target: "infinity_server::services::effects::lifecycle::begin", "module {master} capacitor refund failed: {}", match refund { CallError::Internal(e) => format!("{e:#}"), CallError::User { msg, .. } => msg });
                }
                match error {
                    CallError::User { msg, dict } => cx.notify("OnEffectMessage", vec![Value::str(msg), Value::Dict(dict.into_iter().map(|(key, value)| (Value::str(key), value)).collect())]),
                    CallError::Internal(error) => warn!(target: "infinity_server::services::effects::lifecycle::begin", "module {master} fuel consumption failed: {error:#}"),
                }
                return Err("fuel unavailable");
            }
        };
        match fuel::consume_cycle(&cx, requirements, cycle.source_membership).await {
            Ok(requirements) => cycle.inputs.fuel = Ok(requirements),
            Err(error) => {
                if let Err(refund) = refund_refused_charge(&cx, need).await {
                    warn!(target: "infinity_server::services::effects::lifecycle::begin", "module {master} capacitor refund failed: {}", match refund { CallError::Internal(e) => format!("{e:#}"), CallError::User { msg, .. } => msg });
                }
                match error {
                    CallError::User { msg, dict } => cx.notify("OnEffectMessage", vec![Value::str(msg), Value::Dict(dict.into_iter().map(|(key, value)| (Value::str(key), value)).collect())]),
                    CallError::Internal(error) => warn!(target: "infinity_server::services::effects::lifecycle::begin", "module {master} fuel consumption failed: {error:#}"),
                }
                return Err("fuel unavailable");
            }
        }
        if cycle.effect.kind == EffectKind::SuperWeapon {
            cycle.target = None;
        }
        // The energizer and industrial invulnerability burn once, through the
        // shared heat-damage authority, after the capacitor precharge and
        // before the Running record is accepted. Industrial invulnerability
        // also rechecks the current source and a completed ore or ice lock
        // first: a miss refunds and never writes damage. A refused write
        // refunds the precharge and emits no start or cooldown.
        if cycle.cycles == 0 && matches!(cycle.effect.id as i32, infinity_core::consts::dogma::EFFECT_EMERGENCY_HULL_ENERGIZER | infinity_core::consts::dogma::EFFECT_INDUSTRIAL_INVULNERABILITY) {
            if cycle.effect.id == i64::from(infinity_core::consts::dogma::EFFECT_INDUSTRIAL_INVULNERABILITY) {
                let admitted = cycle.source_membership;
                let (ship, character, module, effect, generation) = (cx.ship_id, cx.char_id, cycle.modules[0].clone(), cycle.presented_effect, cycle.stop.clone());
                let ready = cx.world.with(cx.system_id, move |s| admitted.is_some_and(|membership|
                    super::super::active_cycle::mode_source_current(s, ship, character, membership, &module, effect, &generation)
                    && super::super::industrial_invulnerability::current_ore_or_ice(s, character))).await.unwrap_or(false);
                if !ready {
                    if let Err(refund) = refund_refused_charge(&cx, need).await {
                        warn!(target: "infinity_server::services::effects::lifecycle::begin", "module {master} capacitor refund failed: {}", match refund { CallError::Internal(e) => format!("{e:#}"), CallError::User { msg, .. } => msg });
                    }
                    return Err("source lost");
                }
            }
            if let Err(error) = super::super::active_cycle::burn(&cx, &cycle).await {
                report_cycle_error(&cx, master, "start", error);
                if let Err(refund) = refund_refused_charge(&cx, need).await {
                    warn!(target: "infinity_server::services::effects::lifecycle::begin", "module {master} capacitor refund failed: {}", match refund { CallError::Internal(e) => format!("{e:#}"), CallError::User { msg, .. } => msg });
                }
                return Err("activation burn refused");
            }
        }
        let start_result = if let Some(proof) = entosis_proof {
            if let Some(start) = entosis::begin(&cx, proof, cycle.duration_ms).await {
                cycle.nominal_start = start;
                if cycle.cycles == 0 {
                    crate::services::crimewatch::weapons_activate(&cx.world, cx.char_id);
                }
                Ok(CycleOutcome::Continue)
            } else { Ok(CycleOutcome::Stop("Entosis link refused")) }
        } else { on_cycle_start(&cx, &mut cycle, charged).await };
        match start_result {
            Ok(CycleOutcome::Continue) => {}
            Ok(result) => {
                let reason = match result {
                    CycleOutcome::Stop(reason) => reason,
                    CycleOutcome::Ended { reason, outcome } => { public = Some(outcome); reason }
                    CycleOutcome::Continue => unreachable!(),
                };
                if ((charge_sensitive(resource_kind) && matches!(reason, "out of charges" | "source lost or in warp")
                    || matches!(cycle.effect.kind, EffectKind::RemoteRepair { .. } | EffectKind::CapTransfer | EffectKind::Neutralizer | EffectKind::Nosferatu) && reason == "target lost")
                    || super::super::active_cycle::ship_mode(cycle.effect.id) && reason == "source lost") && need > 0.0 {
                    if let Err(error) = refund_refused_charge(&cx, need).await {
                        warn!(target: "infinity_server::services::effects::lifecycle::begin", "module {master} capacitor refund failed: {}", match error { CallError::Internal(e) => format!("{e:#}"), CallError::User { msg, .. } => msg });
                    }
                }
                for member in &mut cycle.inputs.members { member.pre_cost = None; }
                return Err(reason);
            }
            Err(e) => { for member in &mut cycle.inputs.members { member.pre_cost = None; } report_cycle_error(&cx, master, "start", e); return Err("phase failed"); }
        }
        Ok(())
    }.await;
    let (result, cycle, deadline) = if result.is_ok() {
        // The heat connection runs inside one actor turn on the captured
        // packet, then the cycle returns and the original order continues. A
        // tracked activation connects and validates heat before any visible
        // acceptance, so a failure consumes its record silently in this same
        // turn; a stale admission returns for the ordinary stop. Members
        // whose shot actually fired publish their ramp readout in the same
        // turn. Only `spool_applied` carriers reach it.
        match cx.world.with(cx.system_id, move |s| {
            let (mode, bounded) = (super::super::active_cycle::ship_mode(cycle.effect.id),
                super::super::active_cycle::duration_bounded(cycle.effect.id));
            let deadline = if super::super::active_cycle::tracked(cycle.cx.world.sde(), cycle.modules[0].type_id, cycle.effect.id) {
                if let Err(error) = heat::connect_cycle(s, &cycle) {
                    let mut st = state();
                    let terminal = super::super::active_cycle::terminate(&mut st, master, &cycle.stop);
                    drop(st);
                    if let Some(terminal) = terminal { super::super::active_cycle::apply_terminal(s, terminal); }
                    return (Some((Err(error), None)), cycle);
                }
                if mode {
                    let current = cycle.source_membership.is_some_and(|membership|
                        super::super::active_cycle::mode_source_current(s, cycle.cx.ship_id, cycle.cx.char_id, membership,
                            &cycle.modules[0], cycle.presented_effect, &cycle.stop));
                    if !current { return (None, cycle); }
                }
                if bounded || cycle.cycles == 0 {
                    let panic = cycle.effect.id == i64::from(infinity_core::consts::dogma::EFFECT_INDUSTRIAL_INVULNERABILITY);
                    let batch = if panic { super::super::industrial_invulnerability::prepared_batch(s, &cycle) } else { None };
                    if panic && batch.is_none() { return (None, cycle); }
                    match super::super::active_cycle::accept(s, &mut cycle, batch) {
                        Ok(Some(deadline)) if bounded => Some(deadline),
                        Ok(Some(_)) => None,
                        Ok(None) => return (None, cycle),
                        Err(error) => return (Some((Err(error), None)), cycle),
                    }
                } else if !super::super::active_cycle::running_generation(master, &cycle.stop) {
                    return (None, cycle);
                } else { None }
            } else { None };
            for module in &cycle.modules {
                s.fitted_module_active(cycle.cx.ship_id, module.id, true);
            }
            if super::super::bridge::effect(cycle.effect.id) {
                super::super::bridge::publish_accepted(&cycle);
            }
            if cycle.effect.id == i64::from(infinity_core::consts::dogma::EFFECT_CLONE_JUMP_ACCEPTING)
                || cycle.effect.id == i64::from(infinity_core::consts::dogma::EFFECT_CLONE_RESPAWN_BAY) {
                super::super::clone_bays::publish_accepted(s, &cycle);
            }
            // An active sphere carries a positive `disallowAssistance` value:
            // its first published active bit turns the restriction on, so the
            // source's incoming projections are re-evaluated once inside this
            // actor turn. The refresh needs the still-current activation, the
            // admitted membership and the actually published bit; scripted
            // presentations share the presented id, and later cycles never
            // republish, so they never re-arm it.
            if cycle.cycles == 0
                && cycle.presented_effect == i64::from(infinity_core::consts::dogma::EFFECT_WARP_DISRUPT_SPHERE)
                && activation_current(master, cycle.cx.char_id, &cycle.stop)
                && s.combat_membership_generation(cycle.cx.ship_id) == cycle.source_membership
                && s.with_combat_fit(cycle.cx.ship_id, |fit, _, _|
                    fit.dogma.module_state(master).is_some_and(|(_, active)| active)).unwrap_or(false)
            {
                s.refresh_projection_target(cycle.cx.ship_id);
            }
            let nominal = infinity_core::time::filetime_from_unix_ms(cycle.nominal_start);
            for member in &cycle.inputs.members {
                let Some(applied) = member.spool_applied else { continue };
                let Some(state) = member.spool else { continue };
                if state.binding().is_none() { continue };
                let parameters::MemberPacket::Turret(inputs) = &member.packet else { continue };
                let Some(parameters) = inputs.spool else { continue };
                let max_at = parameters.maximum_at(nominal, state.current(parameters), cycle.duration_ms);
                s.spool_readout_publish(cycle.cx.ship_id, member.module, &cycle.stop, applied, max_at, cycle.cx.char_id);
            }
            // The adaptive hardener installs or reopens its profile in the
            // same actor turn once the authority check and the heat connection
            // have both succeeded; a refused admission stops the activation
            // rather than cycling silently without the mechanic.
            let connection = match if super::super::active_cycle::tracked(cycle.cx.world.sde(), cycle.modules[0].type_id, cycle.effect.id) { Ok(()) } else { heat::connect_cycle(s, &cycle) } {
                Err(error) => Err(error),
                Ok(()) if cycle.effect.id == i64::from(EFFECT_ADAPTIVE_ARMOR_HARDENER) => {
                    let seed = match cycle.inputs.frame.as_ref().map(|frame| &frame.packet) {
                        Some(parameters::MasterPacket::ReactiveArmor(inputs)) => inputs.seed,
                        _ => None,
                    };
                    let admitted = cycle.source_membership.is_some_and(|membership|
                        source_subject_current(s, cycle.cx.ship_id, cycle.cx.char_id, membership,
                            &cycle.modules[0], cycle.presented_effect, &cycle.stop)
                        && s.begin_reactive_armor(cycle.cx.ship_id, membership, cycle.modules[0].id,
                            cycle.modules[0].type_id, &cycle.stop, seed));
                    if admitted { Ok(()) } else {
                        Err(CallError::Internal(anyhow::anyhow!("adaptive armor activation refused")))
                    }
                }
                Ok(()) => Ok(()),
            };
            (Some((connection, deadline)), cycle)
        }).await {
            Some((Some((Ok(()), deadline)), returned)) => {
                let mut result = Ok(());
                if returned.effect.kind == EffectKind::Entosis && returned.cycles == 0
                    && !entosis::publish_start(&cx, &returned).await {
                    result = Err("Entosis link invalidated");
                }
                if result.is_ok() && (returned.effect.kind == EffectKind::Smartbomb || returned.cycles == 0 && matches!(returned.effect.kind, EffectKind::Bomb | EffectKind::FueledLocalRepair { .. } | EffectKind::RemoteRepair { .. } | EffectKind::CapTransfer | EffectKind::Neutralizer | EffectKind::Nosferatu | EffectKind::CapBooster | EffectKind::Ecm | EffectKind::Projected { .. } | EffectKind::BurstJammer | EffectKind::MicroJumpField)) {
                    let retention = if matches!(returned.effect.kind, EffectKind::FueledLocalRepair { .. } | EffectKind::RemoteRepair { .. } | EffectKind::CapTransfer | EffectKind::Neutralizer | EffectKind::Nosferatu | EffectKind::CapBooster | EffectKind::Ecm | EffectKind::Projected { .. }) { FxRetention::Current } else { FxRetention::Transient };
                    // TriglavianBeam is also the mutadaptive repair visual;
                    // its constructor requires the ramp dictionary, but not
                    // the precursor turret's damage-attribute HUD readout.
                    let graphic_info = match returned.inputs.frame.as_ref().map(|frame| &frame.packet) {
                        Some(parameters::MasterPacket::Repair(inputs)) => inputs.spool.map(spool::graphic_info).unwrap_or(Value::None),
                        _ => Value::None,
                    };
                    weapon_fx(&cx, &returned.modules, &returned.effect, returned.target, returned.charge_type, true, returned.duration_ms, returned.repeat, master, &returned.stop, retention, graphic_info);
                }
                (result, Some(returned), deadline)
            }
            Some((Some((Err(error), _)), returned)) => {
                warn!(target: "infinity_server::services::effects::lifecycle::begin", "module {master} heat connection failed: {}", match error { CallError::Internal(e) => format!("{e:#}"), CallError::User { msg, .. } => msg });
                let amount = returned.inputs.frame.as_ref().map(|frame| cycle_discharge(charge_kind(returned.effect.id, returned.effect.kind), returned.charge_type.is_some(), frame.discharge)).unwrap_or(0.0);
                let committed_panic = returned.effect.id == i64::from(infinity_core::consts::dogma::EFFECT_INDUSTRIAL_INVULNERABILITY);
                if amount > 0.0 && !committed_panic {
                    if let Err(refund) = refund_refused_charge(&cx, amount).await {
                        warn!(target: "infinity_server::services::effects::lifecycle::begin", "module {master} capacitor refund failed: {}", match refund { CallError::Internal(e) => format!("{e:#}"), CallError::User { msg, .. } => msg });
                    }
                }
                (Err("heat connection failed"), Some(returned), None)
            }
            Some((None, returned)) => {
                let amount = returned.inputs.frame.as_ref().map(|frame| cycle_discharge(charge_kind(returned.effect.id, returned.effect.kind), returned.charge_type.is_some(), frame.discharge)).unwrap_or(0.0);
                if super::super::active_cycle::ship_mode(returned.effect.id) && amount > 0.0 {
                    if let Err(refund) = refund_refused_charge(&cx, amount).await {
                        warn!(target: "infinity_server::services::effects::lifecycle::begin", "module {master} capacitor refund failed: {}", match refund { CallError::Internal(e) => format!("{e:#}"), CallError::User { msg, .. } => msg });
                    }
                }
                (Err("activation stale"), Some(returned), None)
            }
            None => (Err("system unavailable"), None, None),
        }
    } else { (result, Some(cycle), None) };
    match (result, cycle) {
        (Ok(()), Some(mut cycle)) => {
            for member in &mut cycle.inputs.members { member.pre_cost = None; }
            cycle.cycles += 1;
            Some((cx, cycle, deadline))
        }
        (Err(reason), Some(cycle)) => {
            debug!(target: "infinity_server::services::effects::lifecycle::begin", "module {master} stopped: {reason}");
            cx.world.post(cx.system_id, move |s| {
                if cycle_source_current(s, &cycle) {
                    if let Some(outcome) = public { publish_cycle(&cycle, outcome); }
                    else if check_target && cycle_target_lost(s, &cycle) { publish_cycle(&cycle, ModuleCycleOutcome::TargetLost); }
                }
                super::end::cycle_stop(s, cycle);
            });
            None
        }
        (Err(_), None) | (Ok(()), None) => None,
    }
}
pub(super) async fn cycle_begin_work(cycle: Cycle) {
    let Some((cx, cycle, deadline)) = begin_cycle(cycle).await else { return };
    if let Some(deadline) = deadline {
        cx.world.post(cx.system_id, move |s| {
            s.schedule_at(deadline, move |s| super::super::active_cycle::finish_current(s, cycle));
        });
    } else {
        let (start, duration) = (cycle.nominal_start, cycle.duration_ms);
        cx.world.post(cx.system_id, move |s| {
            schedule_cycle_end(s, start, duration, move |s, end| super::end::cycle_end(s, cycle, end));
        });
    }
}
#[cfg(all(test, feature = "tests-effects"))]
mod tests;
#[cfg(all(test, feature = "tests-effects"))]
mod crimewatch_tests;

