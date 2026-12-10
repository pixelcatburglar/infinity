//! Server-fact normalization for the legacy task engine.
//! No old statistic names or game-ID classification policy live here. The
//! immutable Lua-compiled rules select semantic facts and static type metadata;
//! generic Jumped and live WarpArrived deliberately provide no authority.
use crate::{lua::events::GameEvent, progress::EventEnvelope};

pub(super) struct Fact {
    pub character: i64,
    pub kind: &'static str,
    pub type_id: Option<i32>,
    pub slot_flag: Option<i32>,
    pub count: i64,
    pub quantity: i64,
    pub cycles: i64,
    pub at: i64,
}
impl Fact {
    fn new(character: i64, kind: &'static str, at: i64) -> Self {
        Self { character, kind, type_id: None, slot_flag: None, count: 1, quantity: 0, cycles: 0, at }
    }
}

fn single(envelope: &EventEnvelope) -> Option<Fact> {
    let event = &envelope.event;
    let at = envelope.occurred_at;
    let kind = event.kind();
    let fact = match event {
        GameEvent::Docked { char_id, .. } | GameEvent::Undocked { char_id, .. }
        | GameEvent::WarpCompleted { char_id, .. } | GameEvent::StargateJumped { char_id, .. }
        | GameEvent::WormholeEntered { char_id, .. } | GameEvent::DistributionSiteEntered { char_id, .. }
        | GameEvent::MissionAccepted { char_id, .. } | GameEvent::MissionCompleted { char_id, .. }
        | GameEvent::AgentConversationStarted { char_id, .. } | GameEvent::AgentMissionRequested { char_id, .. }
        | GameEvent::ConversationInvited { char_id, .. } | GameEvent::CorporationJoined { char_id, .. }
        | GameEvent::MailSent { char_id, .. } | GameEvent::ContactAdded { char_id, .. }
        | GameEvent::WreckSalvaged { char_id, .. } => Fact::new(*char_id, kind, at),
        GameEvent::MarketOrderPlaced { char_id, type_id, is_buy, .. } => {
            let mut fact = Fact::new(*char_id, if *is_buy { "MarketBuyOrderPlaced" } else { "MarketSellOrderPlaced" }, at);
            fact.type_id = Some(*type_id);
            fact
        }
        GameEvent::ModuleFitted { char_id, type_id, slot_flag, .. } => {
            let mut fact = Fact::new(*char_id, kind, at);
            fact.type_id = Some(*type_id);
            fact.slot_flag = Some(*slot_flag);
            fact
        }
        GameEvent::ShipBoarded { char_id, type_id, .. } | GameEvent::SkillInjected { char_id, type_id, .. }
        | GameEvent::SkillTrainingStarted { char_id, type_id, .. } => {
            let mut fact = Fact::new(*char_id, kind, at);
            fact.type_id = Some(*type_id);
            fact
        }
        GameEvent::ChargesLoaded { char_id, type_id, quantity, .. } => {
            if *quantity <= 0 { return None; }
            let mut fact = Fact::new(*char_id, kind, at);
            fact.type_id = Some(*type_id);
            fact.quantity = *quantity;
            fact
        }
        GameEvent::MiningLaserActivated { char_id, activation_count, .. } => {
            let mut fact = Fact::new(*char_id, kind, at);
            fact.count = *activation_count;
            fact
        }
        GameEvent::MiningCyclesCompleted { char_id, cycle_count, .. } => {
            let mut fact = Fact::new(*char_id, kind, at);
            fact.cycles = *cycle_count;
            fact
        }
        GameEvent::ManufacturingInstalled { char_id, product_type, scheduled_quantity, .. } => {
            let mut fact = Fact::new(*char_id, kind, at);
            fact.type_id = Some(*product_type);
            fact.quantity = *scheduled_quantity;
            fact
        }
        GameEvent::ManufacturingDelivered { char_id, product_type, quantity, .. } => {
            let mut fact = Fact::new(*char_id, kind, at);
            fact.type_id = Some(*product_type);
            fact.quantity = *quantity;
            fact
        }
        GameEvent::NpcDestroyed { killer_id: Some(character), npc, .. } => {
            let mut fact = Fact::new(*character, kind, at);
            fact.type_id = Some(npc.type_id);
            fact
        }
        GameEvent::LossSettled { char_id, victim, .. } => {
            let mut fact = Fact::new(*char_id, kind, at);
            fact.type_id = Some(victim.type_id);
            fact
        }
        GameEvent::ItemsReprocessed { char_id, .. } => Fact::new(*char_id, kind, at),
        _ => return None,
    };
    Some(fact)
}

pub(super) fn normalize(envelope: &EventEnvelope) -> impl Iterator<Item = Fact> + '_ {
    let ore_reprocessed = match &envelope.event {
        GameEvent::ItemsReprocessed { char_id, had_ore: true, .. } =>
            Some(Fact::new(*char_id, "OreReprocessed", envelope.occurred_at)),
        _ => None,
    };
    let mining = match &envelope.event {
        GameEvent::OreMined { char_id, ore_type, slices, .. } => Some((*char_id, *ore_type, slices)),
        _ => None,
    };
    single(envelope).into_iter().chain(ore_reprocessed).chain(mining.into_iter().flat_map(|(character, type_id, slices)| {
        slices.iter().map(move |slice| {
            let mut fact = Fact::new(character, "OreMined", slice.occurred_at);
            fact.type_id = Some(type_id);
            fact.quantity = slice.quantity;
            fact
        })
    }))
}
