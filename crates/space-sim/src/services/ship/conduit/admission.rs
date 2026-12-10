//! Actor admission and ordered resource preparation for the Conduit consumer.
//! Client sessionChecker.py authorizes jump-capable hulls by their passenger
//! selector; only hulls without one fall back to an online ship portal module.
//! Resident SDE dogma supplies selectors and costs. All selected owners are Ready
//! before game locks; fleet consent and actor eligibility linearize at transition.
use super::*;
use infinity_dogma::Key;
use crate::space::system::boarding::{self, TransitionShipHold};

pub(super) fn price(s: &mut space::System, ship: i64, character: i64, family: i32,
    distance: f64, target: jump_drive::Target) -> Result<(Cost, i32, usize), CallError> {
    let expected = s.pilot_ball(character).filter(|b| b.id == ship && b.cloak == 0 && !b.is_warping()).ok_or_else(refusal)?;
    if expected.type_id == infinity_core::consts::TYPE_CAPSULE || blocked(s, ship) { return Err(refusal()); }
    s.with_combat_fit(ship, |fit, key, _| {
        let hull_selector = fit.dogma.value(key, ATTR_CONDUIT_PASSENGER_ATTRIBUTE);
        let selector = if hull_selector == 0.0 {
            let module = fit.dogma.nodes().iter().filter_map(|(key, node)| match key {
                Key::Module(id) if node.online && PORTALS.iter().skip(1).any(|&(ty, _, _, _)| ty == node.type_id) => Some(*id),
                _ => None,
            }).min().ok_or_else(refusal)?;
            fit.dogma.value(Key::Module(module), ATTR_CONDUIT_PASSENGER_ATTRIBUTE)
        } else {
            let can_jump = fit.dogma.value(key, ATTR_CAN_JUMP);
            if !can_jump.is_finite() || can_jump <= 0.0 { return Err(refusal()); }
            hull_selector
        };
        let list = fit.dogma.value(key, ATTR_JUMP_TARGET_BEACON_LIST);
        let ty = fit.dogma.sde.types.get(family).ok_or_else(refusal)?;
        if !list.is_finite() || list <= 0.0 || list.fract() != 0.0 || list >= i64::MAX as f64
            || !fit.dogma.sde.typelists.contains(list as i64, family, ty.group_id, ty.category_id) { return Err(refusal()); }
        let limit = fit.dogma.value(key, ATTR_CONDUIT_PASSENGERS);
        let rate = fit.dogma.value(key, ATTR_CONDUIT_FUEL_AMOUNT);
        let fuel = fit.dogma.value(key, ATTR_JUMP_FUEL_TYPE);
        let range = fit.dogma.value(key, ATTR_JUMP_RANGE);
        let capacity = fit.dogma.value(key, ATTR_CAPACITOR_CAPACITY);
        let tau = fit.dogma.value(key, ATTR_RECHARGE_RATE);
        let fraction = fit.dogma.value(key, ATTR_JUMP_CAPACITOR_NEED);
        let raw = distance * rate;
        if !selector.is_finite() || selector.fract() != 0.0
            || ![ATTR_BLACK_OPS_CONDUIT_ELIGIBLE, ATTR_INDUSTRIAL_CONDUIT_ELIGIBLE, ATTR_CARRIER_CONDUIT_ELIGIBLE].contains(&(selector as i32))
            || !limit.is_finite() || limit <= 0.0 || limit.fract() != 0.0 || limit >= usize::MAX as f64
            || !rate.is_finite() || rate <= 0.0 || !raw.is_finite() || raw >= i64::MAX as f64
            || !fuel.is_finite() || fuel <= 0.0 || fuel.fract() != 0.0 || fuel > f64::from(i32::MAX)
            || !range.is_finite() || range <= 0.0 || distance > range
            || !capacity.is_finite() || capacity <= 0.0 || !tau.is_finite() || tau <= 0.0
            || !fraction.is_finite() || fraction <= 0.0 || fraction > 1.0 { return Err(refusal()); }
        Ok((Cost { target, fuel: (fuel as i32, raw.trunc() as i64), distance, capacity, tau, capacitor: capacity * fraction }, selector as i32, limit as usize))
    }).ok_or_else(refusal)?
}
fn blocked(s: &mut space::System, ship: i64) -> bool {
    jump_blocked(s, ship, false) || space::sovereignty::links::blocks(s, ship)
        || crate::services::effects::active_cycle::mode_locked(s, ship)
        || s.super_weapon_jump_cloak_until(ship).is_some_and(|until| until > s.now_ms())
}
pub(super) fn passenger(s: &mut space::System, anchor: i64, expected: &OnlineSession, selector: i32) -> Option<f64> {
    let ship = expected.ship_id?;
    let ball = s.pilot_ball(expected.character_id).filter(|b| b.id == ship && b.char_id == Some(expected.character_id)
        && b.owner_id == expected.character_id && b.cloak == 0 && !b.is_warping())?;
    let source = s.ball(anchor)?;
    let gap = space::dist(ball.position_at(s.now_ms()), source.position_at(s.now_ms())) - f64::from(ball.radius) - f64::from(source.radius);
    if !gap.is_finite() || gap > CONDUIT_RANGE_M || !s.visible_to(source.char_id?, ship) || blocked(s, ship) { return None; }
    s.with_combat_fit(ship, |fit, key, _| {
        let eligible = fit.dogma.value(key, selector);
        let fatigue = fit.dogma.value(key, ATTR_JUMP_FATIGUE_MULTIPLIER);
        (eligible.is_finite() && eligible > 0.0 && fatigue.is_finite() && fatigue >= 0.0).then_some(fatigue)
    }).flatten()
}

pub(super) async fn execute(c: &Client, source: i64, dest: i64, family: i32, cost: Cost,
    selection: fleets::conduit::Selection, participants: Vec<(OnlineSession, space::NotifyTx)>,
    completion: Box<dyn FnOnce(Result<Vec<Arrival>, CallError>) + Send>) -> Result<(), CallError> {
    let anchor = participants[0].0.character_id;
    let anchor_ship = participants[0].0.ship_id.ok_or_else(refusal)?;
    let ships: Vec<_> = participants.iter().filter_map(|(e, _)| e.ship_id).collect();
    let source_admission = c.world.admission(source).map_err(db_err)?;
    let held = boarding::quiesce_ship_loaded(&c.world, source, &ships).await.map_err(|r| r.into_call_error(refusal()))?;
    let market = infinity_economy::market::lock().await;
    c.world.system_locked(dest, &market).await.map_err(db_err)?;
    let destination_admission = c.world.admission(dest).map_err(db_err)?;
    let ancestry = super::super::ancestry(&c.sde, dest)?;
    let until = filetime_now() + JUMP_CLOAK_SECONDS * FILETIME_SECOND;
    let mut members = Vec::with_capacity(participants.len());
    for (expected, sender) in &participants {
        if c.world.online_session(expected.character_id).as_ref() != Some(expected) { return Err(refusal()); }
        let character = expected.character_id;
        let ship = expected.ship_id.ok_or_else(refusal)?;
        let position = c.world.with(dest, { let target = cost.target.clone(); move |s| target.arrival(s, anchor) }).await.flatten().ok_or_else(refusal)?;
        let ball = c.world.with(source, move |s| s.sampled_ball(ship)).await.flatten().ok_or_else(refusal)?;
        let row = infinity_storage::dao::items::space_ships::FreeShip { item_id: ship, type_id: ball.type_id, owner_id: ball.owner_id,
            corporation_id: ball.corp_id, alliance_id: ball.alliance_id, pos: position };
        let security = crate::services::crimewatch::security_status(&c.db, character).await?;
        let mut prepared = balls::piloted(&c.db, c.sde.clone(), &row, character, security).await?;
        prepared.ball.cloak = CLOAK_RESTORE;
        prepared.ball.cloak_until = until;
        members.push(boarding::conduit::Member { expected: expected.clone(), prepared, position, fatigue: 0.0, sender: sender.clone() });
    }
    let ship_hold = c.world.lock_ships(&ships).await;
    let mut gates = vec![c.world.lock_condition_snapshot(source.min(dest)).await.map_err(db_err)?];
    if source != dest { gates.push(c.world.lock_condition_snapshot(source.max(dest)).await.map_err(db_err)?); }
    source_admission.check().map_err(db_err)?;
    destination_admission.check().map_err(db_err)?;
    let target = cost.target.clone();
    c.world.with(dest, move |s| target.resolve(s, anchor)).await.flatten().ok_or_else(refusal)?;
    let (transition, cost, members) = c.world.with(source, move |s| {
        let expected: Vec<_> = participants.iter().map(|(e, _)| e.clone()).collect();
        fleets::conduit::commit(&selection, &expected, || {
            let (fresh, selector, limit) = price(s, anchor_ship, anchor, family, cost.distance, cost.target)?;
            if members.len() - 1 > limit { return Err(refusal()); }
            let mut members = members;
            for member in &mut members {
                member.fatigue = if member.expected.character_id == anchor {
                    s.with_combat_fit(anchor_ship, |fit, key, _| fit.dogma.value(key, ATTR_JUMP_FATIGUE_MULTIPLIER)).filter(|v| v.is_finite() && *v >= 0.0).ok_or_else(refusal)?
                } else { passenger(s, anchor_ship, &member.expected, selector).ok_or_else(refusal)? };
            }
            let mut transition = s.begin_condition_transitions(&ships).ok_or_else(refusal)?;
            transition.held_loaded = Some(held);
            transition.ship_hold = Some(TransitionShipHold::Many(ship_hold));
            Ok((transition, fresh, members))
        }).ok_or_else(refusal)?
    }).await.ok_or_else(refusal)??;
    let plan = boarding::conduit::Plan { source, dest, ancestry, cloak_until: until, members, anchor, cost };
    c.world.checkpoint_conduit(c.db.clone(), plan, transition, market, gates,
        (source_admission, Some(destination_admission)), completion).await
}
