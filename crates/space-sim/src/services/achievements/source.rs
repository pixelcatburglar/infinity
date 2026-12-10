//! Projects committed historical terminals into achievement matching inputs.
//! Mirrors achievement contribution-method parameters, not client telemetry. Inputs
//! are the durable event envelope and immutable Sde; no session or database reads
//! occur here. Method bindings and hierarchy selectors belong to compiled policy.
//! Missing gameplay (warfare, discovery, campaigns and shipcasters) has no
//! substitute facts. This server credits all tied maximum effective-damage players;
//! capsule damage/kills remain eligible, while ship-loss credit excludes capsules.

use std::{cmp::Ordering, collections::{BTreeMap, BTreeSet}};
use infinity_core::{binary_amount::{BinaryAmount, ExactBinarySum}, consts::{CATEGORY_ASTEROID, CATEGORY_SHIP, GROUP_CAPSULE}, isk::IskAmount};
use infinity_sde::{Sde, achievement_policy::{Fact, FactParameter, FactValue}};
use infinity_service::facts::{FactContext, FactOrigin, SiteKind};
use crate::{lua::events::{GameEvent, combat::{CombatEntity, ConflictKind, KillParticipant}}, progress::EventEnvelope};
use super::Error;

/// The actual journal variants needed by all currently available method bindings.
pub(super) const KINDS: &[&str] = &[
    "OreMined", "GasHarvested", "Jumped", "StargateJumped", "NpcDestroyed",
    "DamageApplied", "LossSettled", "IndustryJobCompleted", "MissionCompleted",
    "EpicArcCompleted", "ExplorationSiteCompleted", "SignatureResolved",
    "MarketOrderFilled", "WreckSalvaged", "ItemsReprocessed", "DuelAccepted",
    "ExplorationSiteEntered",
    "AbyssalRunCompleted",
];

#[derive(Clone, Debug)]
pub(super) enum Amount { Units(u64), Damage(BinaryAmount), Isk(IskAmount) }
#[derive(Clone, Debug)]
pub(super) struct SourceFact {
    pub character: i64,
    pub at: i64,
    pub amount: Amount,
    pub fact: Fact,
}

fn value(value_type: &str, value: impl ToString) -> FactValue {
    FactValue { value_type: value_type.into(), value: value.to_string() }
}
fn parameter(key: &str, values: Vec<FactValue>) -> FactParameter {
    FactParameter { key: key.into(), values }
}
fn location(system: Option<i64>) -> Vec<FactParameter> {
    system.map(|id| vec![parameter("location", vec![value("solarsystem", id)])]).unwrap_or_default()
}
fn security(parameters: &mut Vec<FactParameter>, system: Option<i64>) {
    if let Some(id) = system {
        parameters.push(parameter("security_class", vec![value("solarsystem", id)]));
    }
}
fn target(parameters: &mut Vec<FactParameter>, ship_key: &str, identity_key: &str, entity: &CombatEntity) {
    parameters.push(parameter(ship_key, vec![value("ship_type", entity.type_id)]));
    let mut identities = Vec::new();
    for (kind, id) in [("character", entity.character_id), ("corporation", entity.corporation_id),
        ("alliance", entity.alliance_id), ("faction", entity.faction_id)] {
        if let Some(id) = id { identities.push(value(kind, id)); }
    }
    parameters.push(parameter(identity_key, identities));
}
fn source(character: i64, at: i64, kind: &str, amount: Amount, parameters: Vec<FactParameter>, member: Option<FactValue>) -> SourceFact {
    // Exact fractional amounts only use this sentinel for policy eligibility;
    // the consumer applies the raw amount with retained per-achievement carry.
    let units = match &amount { Amount::Units(units) => *units, _ => 1 };
    SourceFact { character, at, amount, fact: Fact { kind: kind.into(), amount: units, parameters, member } }
}
fn units(character: i64, at: i64, kind: &str, parameters: Vec<FactParameter>, member: Option<FactValue>) -> SourceFact {
    source(character, at, kind, Amount::Units(1), parameters, member)
}
fn natural(context: &FactContext) -> bool { context.origin == FactOrigin::Natural }

/// Aggregate accepted positive effective damage by controlling character before
/// choosing winners. Different ships/drones for one character are not competitors.
fn most_damage(participants: &[KillParticipant], victim: i64) -> Result<Vec<i64>, Error> {
    let mut totals = BTreeMap::<i64, ExactBinarySum>::new();
    for participant in participants {
        if participant.character_id == victim || participant.entity.character_id != Some(participant.character_id)
            || participant.damage.coefficient == "0" { continue; }
        totals.entry(participant.character_id).or_default().add_amount(&participant.damage)?;
    }
    let Some(maximum) = totals.values().max_by(|a, b| a.cmp_amount(b)) else { return Ok(Vec::new()); };
    Ok(totals.iter().filter(|(_, amount)| amount.cmp_amount(maximum) == Ordering::Equal).map(|(&id, _)| id).collect())
}

pub(super) fn normalize(envelope: &EventEnvelope, sde: &Sde) -> Result<Vec<SourceFact>, Error> {
    let mut facts = Vec::new();
    // The progress consumer validates the durable receipt. GM/QA resource contexts
    // cannot become natural achievement contributions merely by being journalled.
    if envelope.origin == "gm" || envelope.origin == "qa" { return Ok(facts); }
    match &envelope.event {
        GameEvent::OreMined { char_id, ore_type, context, slices }
        | GameEvent::GasHarvested { char_id, gas_type: ore_type, context, slices } if natural(context) => {
            for slice in slices {
                if slice.quantity <= 0 { continue; }
                let mut parameters = location(context.system_id);
                parameters.push(parameter("mineable_ore_type", vec![value("ore_type", ore_type)]));
                facts.push(source(*char_id, slice.occurred_at, "ResourceGathered", Amount::Units(u64::try_from(slice.quantity).map_err(|e| Error::Internal(e.into()))?), parameters, None));
            }
        }
        GameEvent::Jumped { char_id, from_system_id, to_system_id, .. } if from_system_id != to_system_id => {
            facts.push(units(*char_id, envelope.occurred_at, "SolarSystemVisited", location(Some(*to_system_id)), Some(value("solarsystem", to_system_id))));
        }
        GameEvent::StargateJumped { char_id, to_system_id, occurred_at, gate_id, .. } => {
            let mut parameters = location(Some(*to_system_id));
            if let Some(gate) = gate_id { parameters.push(parameter("stargate", vec![value("stargate", gate)])); }
            facts.push(units(*char_id, *occurred_at, "StargateJumped", parameters, gate_id.map(|gate| value("stargate", gate))));
        }
        GameEvent::NpcDestroyed { killer_id: Some(character), npc, system_id, occurred_at, context, .. }
            if natural(context) && npc.character_id.is_none() && sde.types.get(npc.type_id).is_some_and(|t| t.category_id == Some(CATEGORY_SHIP)) => {
            let mut parameters = location(Some(*system_id));
            security(&mut parameters, Some(*system_id));
            facts.push(units(*character, *occurred_at, "NpcDestroyed", parameters, None));
        }
        GameEvent::DamageApplied { char_id: Some(character), source: attacker, target: damaged, context, slices, .. }
            if natural(context) && attacker.character_id == Some(*character) && damaged.character_id.is_some_and(|id| id != *character)
                && sde.types.get(damaged.type_id).is_some_and(|t| t.category_id == Some(CATEGORY_SHIP)) => {
            let mut parameters = location(context.system_id);
            target(&mut parameters, "damaged_ship", "damaged_identity", damaged);
            for slice in slices {
                if slice.amount.coefficient == "0" { continue; }
                facts.push(source(*character, slice.first_occurred_at, "CapsuleerDamaged", Amount::Damage(slice.amount.clone()), parameters.clone(), None));
            }
        }
        GameEvent::LossSettled { char_id, victim, context, occurred_at, participants, conflict, .. } if natural(context) => {
            if victim.character_id == Some(*char_id) {
                let mut parameters = location(context.system_id);
                target(&mut parameters, "destroyed_ship", "destroyed_identity", victim);
                security(&mut parameters, context.system_id);
                for character in most_damage(participants, *char_id)? {
                    facts.push(units(character, *occurred_at, "CapsuleerMostDamageKill", parameters.clone(), None));
                }
                if matches!(conflict, ConflictKind::PlayerVersusPlayer | ConflictKind::Npc)
                    && sde.types.get(victim.type_id).is_some_and(|t| t.category_id == Some(CATEGORY_SHIP) && t.group_id != Some(GROUP_CAPSULE)) {
                    let mut parameters = location(context.system_id);
                    parameters.push(parameter("lost_ship", vec![value("ship_type", victim.type_id)]));
                    facts.push(units(*char_id, *occurred_at, "ShipLostInBattle", parameters, None));
                }
            }
        }
        GameEvent::IndustryJobCompleted { char_id, successful_runs, outputs, occurred_at, context, .. } if natural(context) && *successful_runs > 0 => {
            // One job, one fact: matching any number of its outputs must not
            // multiply the contribution to the same achievement.
            let values: BTreeSet<_> = outputs.iter().filter(|output| output.quantity > 0)
                .map(|output| value("item_type", output.type_id)).collect();
            facts.push(units(*char_id, *occurred_at, "IndustryJobCompleted", vec![parameter("output_item_type", values.into_iter().collect())], None));
        }
        GameEvent::MissionCompleted { char_id, mission_id, details: Some(details), .. } => {
            let parameters = vec![parameter("agent_division", vec![value("division", details.agent_division)]),
                parameter("agent_level", vec![value("level", details.agent_level)]),
                parameter("agent_faction", vec![value("faction", details.agent_faction)]),
                parameter("mission", vec![value("mission", mission_id)])];
            facts.push(units(*char_id, details.occurred_at, "MissionCompleted", parameters, Some(value("mission", mission_id))));
        }
        GameEvent::EpicArcCompleted { char_id, faction_id, occurred_at, .. } => {
            let parameters = faction_id.map(|id| vec![parameter("faction", vec![value("faction", id)])]).unwrap_or_default();
            facts.push(units(*char_id, *occurred_at, "EpicArcCompleted", parameters, faction_id.map(|id| value("faction", id))));
        }
        GameEvent::ExplorationSiteEntered { char_id, dungeon_type, archetype, occurred_at, .. } => {
            let mut parameters = vec![parameter("dungeon_type", vec![value("dungeon", dungeon_type)])];
            if let Some(archetype) = archetype { parameters.push(parameter("dungeon_archetype", vec![value("archetype", archetype)])); }
            facts.push(units(*char_id, *occurred_at, "ExplorationSiteEntered", parameters, Some(value("dungeon", dungeon_type))));
        }
        GameEvent::AbyssalRunCompleted { char_id, occurred_at, .. } => {
            facts.push(units(*char_id, *occurred_at, "AbyssalRunCompleted", Vec::new(), None));
        }
        GameEvent::ExplorationSiteCompleted { kind, participants, occurred_at, .. } => {
            let specific = match kind { SiteKind::Combat => "CombatSiteCompleted", SiteKind::Data => "DataSiteCompleted", SiteKind::Relic => "RelicSiteCompleted" };
            for character in participants.iter().copied().collect::<BTreeSet<_>>() {
                facts.push(units(character, *occurred_at, specific, Vec::new(), None));
                if matches!(kind, SiteKind::Data | SiteKind::Relic) {
                    facts.push(units(character, *occurred_at, "DataOrRelicSiteCompleted", Vec::new(), None));
                }
            }
        }
        GameEvent::SignatureResolved { char_id, occurred_at, context, .. } if natural(context) => {
            // The producer's persistent (character,site) mark_scanned guard
            // emits only the first resolution, beyond ordinary receipt replay.
            facts.push(units(*char_id, *occurred_at, "SignatureResolved", Vec::new(), None));
        }
        GameEvent::MarketOrderFilled { details: Some(details), .. } if details.regional
            && details.buyer_owner_id != details.seller_owner_id
            && !(details.buyer_issuer_id.is_some() && details.buyer_issuer_id == details.seller_issuer_id)
            && details.gross.cents() > 0 => {
            for (character, kind) in [(details.buyer_issuer_id, "RegionalMarketPurchased"), (details.seller_issuer_id, "RegionalMarketSold")] {
                if let Some(character) = character {
                    facts.push(source(character, details.occurred_at, kind, Amount::Isk(details.gross), Vec::new(), None));
                }
            }
        }
        GameEvent::WreckSalvaged { char_id, occurred_at, context, .. } if natural(context) => {
            facts.push(units(*char_id, *occurred_at, "WreckSalvaged", Vec::new(), None));
        }
        GameEvent::ItemsReprocessed { char_id, occurred_at, inputs, .. } => {
            for input in inputs {
                if input.quantity <= 0 || !sde.types.get(input.type_id).is_some_and(|t| t.category_id == Some(CATEGORY_ASTEROID)) { continue; }
                facts.push(source(*char_id, *occurred_at, "OreReprocessed", Amount::Units(u64::try_from(input.quantity).map_err(|e| Error::Internal(e.into()))?),
                    vec![parameter("reprocessed_ore_type", vec![value("ore_type", input.type_id)])], None));
            }
        }
        GameEvent::DuelAccepted { challenger_id, challenged_id, occurred_at, .. } => {
            for character in [*challenger_id, *challenged_id].into_iter().collect::<BTreeSet<_>>() {
                facts.push(units(character, *occurred_at, "DuelAccepted", Vec::new(), None));
            }
        }
        _ => {}
    }
    Ok(facts)
}

#[cfg(all(test, feature = "tests-content"))]
mod tests;
