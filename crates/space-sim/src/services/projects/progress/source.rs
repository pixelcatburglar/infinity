//! Immutable project inputs projected from committed authoritative source envelopes.
//! Mirrors the corporation contribution method filters, not notification/GM events.
//! Event-time organization is retained; current membership never repairs missing
//! provenance. Combat actions remain separate through policy caps and aggregation.
use std::collections::BTreeMap;
use infinity_core::binary_amount::BinaryAmount;
use infinity_service::facts::{FactContext, FactOrigin, LoyaltyReason};
use infinity_sde::Sde;
use crate::{lua::{events::{GameEvent, combat::{CombatEntity, CombatActionKind, ConflictKind, LossValuation}}, content::corporation_projects::model::{Fact, Filter, Method}}, progress::{EventEnvelope, codec::SCHEMA_VERSION}};
use super::super::Error;

/// Server-authored hacking-container parameter codes in catalogue version 1.0.0.
const HACK_KIND_DATA: i64 = 1;
/// Server-authored hacking-container parameter codes in catalogue version 1.0.0.
const HACK_KIND_RELIC: i64 = 2;

pub(super) const KINDS: &[&str] = &[
    "CombatActionsApplied", "NpcDestroyed", "OreMined", "ManufacturingInstalled",
    "PlayerKillCredited", "SignatureResolved", "WreckSalvaged", "LoyaltyPointsEarned", "LossSettled",
    "GasHarvested", "ContainerHacked", "WarpScrambleApplied", "EverMarksEarned", "DailyGoalCompleted", "StargateJumped",
];
#[derive(Clone, Debug)]
pub(super) enum Amount {
    Units(u64),
    /// Shield, armor, hull from one accepted action, never an interval sum.
    Layers([BinaryAmount; 3]),
    /// Frozen loss inputs; policy chooses destroyed fittings/body implants only.
    InsuredLoss(LossValuation),
}
#[derive(Clone, Debug)]
pub(super) struct Action { pub at: i64, pub amount: Amount }
#[derive(Clone, Debug)]
pub(super) struct SourceFact {
    pub actor: i64, pub corporation: Option<i64>, pub fact: Fact, pub actions: Vec<Action>,
}
fn invalid() -> Error { Error::Invalid }
fn add(fields: &mut BTreeMap<Filter, Vec<i64>>, field: Filter, value: Option<i64>) {
    if let Some(value) = value { fields.entry(field).or_default().push(value); }
}
fn item(fields: &mut BTreeMap<Filter, Vec<i64>>, sde: &Sde, type_id: i32) {
    add(fields, Filter::ItemType, Some(i64::from(type_id)));
    add(fields, Filter::ItemGroup, sde.types.get(type_id).and_then(|t| t.group_id).map(i64::from));
}
fn hull(fields: &mut BTreeMap<Filter, Vec<i64>>, sde: &Sde, target: &CombatEntity) {
    add(fields, Filter::ShipType, Some(i64::from(target.type_id)));
    add(fields, Filter::ShipClass, sde.types.ship_class(target.type_id).map(i64::from));
}
fn identities(fields: &mut BTreeMap<Filter, Vec<i64>>, target: &CombatEntity) {
    add(fields, Filter::Character, target.character_id);
    add(fields, Filter::Corporation, target.corporation_id);
    add(fields, Filter::Alliance, target.alliance_id);
    add(fields, Filter::Faction, target.faction_id);
}
fn entity(fields: &mut BTreeMap<Filter, Vec<i64>>, sde: &Sde, target: &CombatEntity) {
    hull(fields, sde, target);
    identities(fields, target);
}
fn units(at: i64, quantity: i64) -> Result<Vec<Action>, Error> {
    let amount = u64::try_from(quantity).ok().filter(|n| *n > 0).ok_or_else(invalid)?;
    Ok(vec![Action { at, amount: Amount::Units(amount) }])
}
fn one(at: i64) -> Vec<Action> { vec![Action { at, amount: Amount::Units(1) }] }
fn projected(actor: i64, corporation: Option<i64>, method: Method, fields: BTreeMap<Filter, Vec<i64>>, actions: Vec<Action>) -> SourceFact {
    SourceFact { actor, corporation, fact: Fact { method, fields }, actions }
}

pub(super) fn map(envelope: &EventEnvelope, sde: &Sde) -> Result<Vec<SourceFact>, Error> {
    if envelope.schema_version != SCHEMA_VERSION || envelope.kind != envelope.event.kind()
        || !KINDS.contains(&envelope.kind.as_str()) || envelope.ordinal < 0 || envelope.occurred_at <= 0 {
        return Err(invalid());
    }
    let invocation = matches!(envelope.event, GameEvent::SignatureResolved { .. } | GameEvent::LoyaltyPointsEarned { .. } | GameEvent::ContainerHacked { .. });
    if if invocation {
        envelope.source_namespace.is_empty() || envelope.source_namespace == "business" || envelope.source_key != envelope.ordinal.to_string()
    } else { envelope.source_namespace != "business" } { return Err(invalid()); }
    if let GameEvent::StargateJumped { char_id, from_system_id, to_system_id, occurred_at, .. } = &envelope.event {
        if envelope.subject_character_id != Some(*char_id) || envelope.occurred_at != *occurred_at
            || envelope.origin != "server" || serde_json::from_str::<serde_json::Value>(&envelope.context).ok() != Some(serde_json::json!({}))
            || from_system_id == to_system_id { return Err(invalid()); }
        return Ok(vec![projected(*char_id, None, Method::SpaceJump, BTreeMap::new(), one(*occurred_at))]);
    }
    let metadata = envelope.event.resource_metadata()
        .or_else(|| crate::lua::events::combat::metadata(&envelope.event))
        .or_else(|| crate::lua::events::goals::metadata(&envelope.event));
    let stored: FactContext = serde_json::from_str(&envelope.context).map_err(|error| Error::from(anyhow::Error::from(error)))?;
    let context = if let Some((at, context)) = metadata {
        if stored != *context || envelope.occurred_at != at { return Err(invalid()); }
        context
    } else { return Err(invalid()); };
    if envelope.origin != context.origin.as_str() { return Err(invalid()); }
    if context.origin != FactOrigin::Natural { return Ok(Vec::new()); }
    let corporation = context.corporation_id;
    let mut fields = BTreeMap::new();
    add(&mut fields, Filter::SolarSystem, context.system_id);
    if let Some(system) = context.system_id.and_then(|id| sde.map.system(id)) {
        add(&mut fields, Filter::Constellation, system.constellation_id);
        add(&mut fields, Filter::Region, system.region_id);
    }
    let (actor, method, actions) = match &envelope.event {
        GameEvent::CombatActionsApplied { char_id, source, target, action_kind, actions, .. } => {
            let Some(actor) = char_id else { return Ok(Vec::new()); };
            if source.character_id.is_some_and(|id| id != *actor) || source.corporation_id.is_some_and(|id| Some(id) != corporation) { return Err(invalid()); }
            entity(&mut fields, sde, target);
            let method = match action_kind { CombatActionKind::Damage => Method::DamageShip, CombatActionKind::RemoteRepair => Method::RemoteRepairShield };
            let actions: Vec<_> = actions.iter().map(|action| Action { at: action.occurred_at, amount: Amount::Layers(action.amounts.clone()) }).collect();
            if *action_kind == CombatActionKind::RemoteRepair {
                let armor = projected(*actor, corporation, Method::RemoteRepairArmor, fields.clone(), actions.clone());
                let shield = projected(*actor, corporation, method, fields, actions);
                if envelope.subject_character_id != Some(*actor) { return Err(invalid()); }
                return Ok(vec![shield, armor]);
            }
            (*actor, method, actions)
        }
        GameEvent::NpcDestroyed { killer_id, killer, npc, occurred_at, .. } => {
            let Some(actor) = killer_id else { return Ok(Vec::new()); };
            if killer.as_ref().and_then(|value| value.character_id) != Some(*actor) { return Err(invalid()); }
            entity(&mut fields, sde, npc);
            (*actor, Method::KillNPC, one(*occurred_at))
        }
        GameEvent::OreMined { char_id, ore_type, slices, .. }
        | GameEvent::GasHarvested { char_id, gas_type: ore_type, slices, .. } => {
            item(&mut fields, sde, *ore_type);
            let mut actions = Vec::with_capacity(slices.len());
            for slice in slices {
                let quantity = u64::try_from(slice.quantity).ok().filter(|value| *value > 0).ok_or_else(invalid)?;
                actions.push(Action { at: slice.occurred_at, amount: Amount::Units(quantity) });
            }
            let method = if matches!(&envelope.event, GameEvent::GasHarvested { .. }) { Method::HarvestGas } else { Method::MineOre };
            (*char_id, method, actions)
        }
        GameEvent::ManufacturingInstalled { char_id, product_type, scheduled_quantity, facility_id, owner_is_corporation, occurred_at, .. } => {
            item(&mut fields, sde, *product_type);
            add(&mut fields, Filter::Facility, Some(*facility_id));
            add(&mut fields, Filter::OwnerKind, Some(i64::from(*owner_is_corporation)));
            (*char_id, Method::ManufactureItem, units(*occurred_at, *scheduled_quantity)?)
        }
        GameEvent::PlayerKillCredited { char_id, attacker, victim, final_blow, occurred_at, .. } => {
            if !final_blow { return Ok(Vec::new()); }
            if attacker.corporation_id != corporation { return Err(invalid()); }
            add(&mut fields, Filter::Conflict, Some(1));
            entity(&mut fields, sde, victim);
            (*char_id, Method::DestroyPlayerShip, one(*occurred_at))
        }
        GameEvent::SignatureResolved { char_id, signature_type, archetype, occurred_at, .. } => {
            add(&mut fields, Filter::SignatureType, Some(*signature_type));
            add(&mut fields, Filter::Archetype, *archetype);
            (*char_id, Method::ScanSignature, one(*occurred_at))
        }
        GameEvent::WreckSalvaged { char_id, wreck_type, occurred_at, .. } => {
            item(&mut fields, sde, *wreck_type);
            (*char_id, Method::SalvageWreck, one(*occurred_at))
        }
        GameEvent::LoyaltyPointsEarned { char_id, issuer_id, amount, reason, occurred_at, .. } => {
            if *reason != LoyaltyReason::MissionReward { return Ok(Vec::new()); }
            add(&mut fields, Filter::Issuer, Some(*issuer_id));
            (*char_id, Method::EarnLoyaltyPoints, units(*occurred_at, *amount)?)
        }
        GameEvent::LossSettled { char_id, victim, final_blow, conflict, valuation, occurred_at, .. } => {
            if *conflict != ConflictKind::PlayerVersusPlayer || final_blow.as_ref().and_then(|value| value.character_id).is_none() { return Ok(Vec::new()); }
            if victim.character_id != Some(*char_id) || victim.corporation_id != corporation { return Err(invalid()); }
            add(&mut fields, Filter::Conflict, Some(1));
            hull(&mut fields, sde, victim);
            identities(&mut fields, final_blow.as_ref().ok_or_else(invalid)?);
            if envelope.subject_character_id != Some(*char_id) { return Err(invalid()); }
            return Ok(vec![
                projected(*char_id, corporation, Method::ShipLoss, fields.clone(), one(*occurred_at)),
                projected(*char_id, corporation, Method::ShipInsurance, fields, vec![Action { at: *occurred_at, amount: Amount::InsuredLoss(valuation.clone()) }]),
            ]);
        }
        GameEvent::ContainerHacked { char_id, container_type, archetype, hack_kind, occurred_at, .. } => {
            item(&mut fields, sde, *container_type);
            add(&mut fields, Filter::Archetype, *archetype);
            add(&mut fields, Filter::HackKind, Some(match hack_kind {
                crate::lua::events::resources::HackKind::Data => HACK_KIND_DATA,
                crate::lua::events::resources::HackKind::Relic => HACK_KIND_RELIC,
            }));
            (*char_id, Method::HackContainer, one(*occurred_at))
        }
        GameEvent::WarpScrambleApplied { char_id, target, slices, .. } => {
            let Some(actor) = char_id else { return Ok(Vec::new()); };
            entity(&mut fields, sde, target);
            let actions = slices.iter().filter(|slice| slice.successful_count > 0)
                .map(|slice| Action { at: slice.first_occurred_at, amount: Amount::Units(slice.successful_count) }).collect();
            (*actor, Method::WarpScramble, actions)
        }
        GameEvent::EverMarksEarned { char_id, amount, occurred_at, .. } =>
            (*char_id, Method::EarnEverMarks, units(*occurred_at, *amount)?),
        GameEvent::DailyGoalCompleted { char_id, category, paid, reason, occurred_at, .. } => {
            if *paid || *category != crate::lua::events::goals::GoalCategory::Ordinary
                || *reason != infinity_service::facts::CompletionReason::Natural { return Ok(Vec::new()); }
            (*char_id, Method::CompleteGoal, one(*occurred_at))
        }
        _ => return Err(invalid()),
    };
    if envelope.subject_character_id != Some(actor) { return Err(invalid()); }
    Ok(vec![projected(actor, corporation, method, fields, actions)])
}
