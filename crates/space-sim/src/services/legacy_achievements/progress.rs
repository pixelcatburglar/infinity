//! Durable legacy task consumer on the existing progress Registry and receipts.
//! Committed facts use the process-lifetime compiled Sde policy; delivery never
//! invokes Lua. The existing driver owns claim/ACK/retry and Db-Outbox commit.
//! No inventory, UUID achievement or reward state is touched.
use std::collections::BTreeMap;
use crate::{db::{Transaction, outbox::Outbox}, lua::events::GameEvent,
    progress::{ApplyError, DeliveryMode, DurableRegistration, EventEnvelope}};
use infinity_sde::{Sde, legacy_achievements::{Measure, ServerRule}};
use infinity_storage::{dao::legacy_achievements as dao, transaction::TxFuture};
use infinity_service::call::CallError;
use super::{source::{self, Fact}, state};

const KINDS: &[&str] = &[
    "Docked", "Undocked", "WarpCompleted", "StargateJumped", "WormholeEntered",
    "DistributionSiteEntered", "MissionAccepted", "MissionCompleted",
    "AgentConversationStarted", "AgentMissionRequested", "MarketOrderPlaced",
    "ModuleFitted", "ChargesLoaded", "ShipBoarded", "SkillTrainingStarted",
    "SkillInjected", "CorporationJoined", "MailSent", "ContactAdded",
    "ConversationInvited", "ManufacturingInstalled", "ManufacturingDelivered",
    "WreckSalvaged", "NpcDestroyed", "LossSettled", "OreMined",
    "MiningCyclesCompleted", "MiningLaserActivated", "ItemsReprocessed",
];

pub fn registration() -> DurableRegistration {
    DurableRegistration { consumer_key: "legacy-achievements", kinds: KINDS, mode: DeliveryMode::Direct(handler) }
}

fn matches(rule: &ServerRule, fact: &Fact, sde: &Sde) -> bool {
    if rule.kind != fact.kind { return false; }
    let ty = fact.type_id.and_then(|id| sde.types.get(id));
    (rule.type_ids.is_empty() || fact.type_id.is_some_and(|id| rule.type_ids.contains(&id)))
        && (rule.group_ids.is_empty() || ty.and_then(|ty| ty.group_id).is_some_and(|id| rule.group_ids.contains(&id)))
        && !ty.and_then(|ty| ty.group_id).is_some_and(|id| rule.exclude_group_ids.contains(&id))
        && (rule.slot_flags.is_empty() || fact.slot_flag.is_some_and(|flag| rule.slot_flags.contains(&flag)))
        && (rule.effect_ids.is_empty() || ty.is_some_and(|ty|
            ty.effects().iter().any(|effect| rule.effect_ids.contains(&i64::from(effect.effect_id)))))
}

fn handler<'a, 'tx>(tx: &'a Transaction<'tx>, _: &'a mut Outbox, sde: &'a Sde, envelope: &'a EventEnvelope) -> TxFuture<'a, (), ApplyError> {
    Box::pin(async move {
        // QA/GM facts do not stand in for actual player actions. Plain original
        // business facts use the journal's default server origin.
        if envelope.origin != "server" && envelope.origin != "natural" { return Ok(()); }
        for fact in source::normalize(envelope) {
            if envelope.subject_character_id != Some(fact.character) {
                return Err(ApplyError::Permanent(CallError::Internal(anyhow::anyhow!("legacy fact subject mismatch"))));
            }
            let row = dao::lock(tx, fact.character).await?;
            if matches!(envelope.event, GameEvent::WarpCompleted { .. }) {
                dao::mark_warp_completed(tx, fact.character).await?;
            }
            // One source can contribute to several authored statistics. Fold
            // and write in event-name order under the character's existing row.
            let mut increments = BTreeMap::new();
            for rule in sde.legacy_achievements.server_rules().filter(|rule| matches(rule, &fact, sde)) {
                let amount = match rule.measure { Measure::Count => fact.count, Measure::Quantity => fact.quantity, Measure::Cycles => fact.cycles };
                if amount > 0 { increments.insert(rule.event.as_str(), amount); }
            }
            for (event, amount) in increments { dao::increment(tx, fact.character, event, amount).await?; }
            state::evaluate(tx, sde, fact.character, row, false, &BTreeMap::new(), fact.at).await?;
        }
        Ok(())
    })
}
