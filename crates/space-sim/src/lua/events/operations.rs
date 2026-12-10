//! Subject and historical occurrence routing for committed player operations.
//! These facts use the existing progress journal, not a client protocol or a
//! separate event bus. Operations without a historical timestamp use the
//! outbox's captured occurrence time and default server context.
use super::GameEvent;

pub(crate) fn subject(event: &GameEvent) -> Option<i64> {
    match event {
        GameEvent::WarpCompleted { char_id, .. } | GameEvent::ModuleFitted { char_id, .. }
        | GameEvent::ChargesLoaded { char_id, .. } | GameEvent::ShipBoarded { char_id, .. }
        | GameEvent::AgentConversationStarted { char_id, .. } | GameEvent::AgentMissionRequested { char_id, .. }
        | GameEvent::ConversationInvited { char_id, .. } | GameEvent::SkillTrainingStarted { char_id, .. }
        | GameEvent::SkillInjected { char_id, .. } | GameEvent::CorporationJoined { char_id, .. }
        | GameEvent::MailSent { char_id, .. } | GameEvent::ContactAdded { char_id, .. }
        | GameEvent::ItemsReprocessed { char_id, .. } | GameEvent::StargateJumped { char_id, .. }
        | GameEvent::WormholeEntered { char_id, .. } | GameEvent::DistributionSiteEntered { char_id, .. }
        | GameEvent::IndustryJobCompleted { char_id, .. } | GameEvent::EpicArcCompleted { char_id, .. }
        | GameEvent::ExplorationSiteEntered { char_id, .. }
        | GameEvent::AbyssalRunCompleted { char_id, .. }
        | GameEvent::MiningCyclesCompleted { char_id, .. } | GameEvent::MiningLaserActivated { char_id, .. } => Some(*char_id),
        _ => None,
    }
}

pub(crate) fn occurred_at(event: &GameEvent) -> Option<i64> {
    match event {
        GameEvent::SkillTrainingStarted { occurred_at, .. } | GameEvent::SkillInjected { occurred_at, .. }
        | GameEvent::CorporationJoined { occurred_at, .. } | GameEvent::MailSent { occurred_at, .. }
        | GameEvent::ContactAdded { occurred_at, .. } | GameEvent::ItemsReprocessed { occurred_at, .. }
        | GameEvent::StargateJumped { occurred_at, .. } | GameEvent::WormholeEntered { occurred_at, .. }
        | GameEvent::DistributionSiteEntered { occurred_at, .. } | GameEvent::MiningCyclesCompleted { occurred_at, .. }
        | GameEvent::MiningLaserActivated { occurred_at, .. } => Some(*occurred_at),
        GameEvent::IndustryJobCompleted { occurred_at, .. } | GameEvent::EpicArcCompleted { occurred_at, .. }
        | GameEvent::ExplorationSiteEntered { occurred_at, .. } | GameEvent::ExplorationSiteCompleted { occurred_at, .. }
        | GameEvent::AbyssalRunCompleted { occurred_at, .. }
        | GameEvent::DuelAccepted { occurred_at, .. } => Some(*occurred_at),
        GameEvent::MarketOrderFilled { details: Some(details), .. } => Some(details.occurred_at),
        GameEvent::MissionCompleted { details: Some(details), .. } => Some(details.occurred_at),
        _ => None,
    }
}
