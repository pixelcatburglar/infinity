//! Closed mission offers, acceptance, completion and epic-arc state.
//! Mirrors station agent services using game.missions and the shared SDE.
//! Encounter actors, warp and character-fit loading remain real server adapters.
use infinity_core::vector::V3;
pub mod mechanics;
pub mod inventory;
pub mod acceptance;
pub mod protocol;
pub mod dialogue;
pub mod gm;
pub mod epic_arc_status;
pub mod tracker;
pub mod research;

/// Client appConst.agentMissionStateOffered.
pub const STATE_OFFERED: i32 = 1;
/// Client appConst.agentMissionStateAccepted.
pub const STATE_ACCEPTED: i32 = 2;
#[derive(Clone, Copy)]
pub struct Agent {
    pub id: i64,
    pub type_id: i64,
    /// The agent's NPC division (retail `divisionID`): it picks the LP Connections
    /// skill applied to its offers' reward quote.
    pub division_id: i64,
    pub level: i64,
    pub station_id: i64,
    pub system_id: i64,
    pub corp_id: i64,
    pub faction_id: i64,
}
/// What a mission asks for (its content template).
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    Kill,
    Talk,
    Courier,
    Trade,
    Interaction,
}

impl Kind {
    fn of_template(template: &str) -> Kind {
        match template.rsplit('_').next().unwrap_or("") {
            t if t.ends_with("TalkToAgentMission") => Kind::Talk,
            t if t.ends_with("CourierMission") => Kind::Courier,
            t if t.ends_with("TradeMission") => Kind::Trade,
            t if t.ends_with("AgentInteractionMission") => Kind::Interaction,
            _ => Kind::Kill,
        }
    }

    fn code(self) -> &'static str {
        match self {
            Kind::Kill => "kill",
            Kind::Talk => "talk",
            Kind::Courier => "courier",
            Kind::Trade => "trade",
            Kind::Interaction => "interaction",
        }
    }

    fn of_code(code: &str) -> Kind {
        match code {
            "talk" => Kind::Talk,
            "courier" => Kind::Courier,
            "trade" => Kind::Trade,
            "interaction" => Kind::Interaction,
            _ => Kind::Kill,
        }
    }

    /// The journal's mission type label (UI/Agents/MissionTypes/*).
    fn journal_label(self, arc: bool) -> &'static str {
        match (self, arc) {
            (Kind::Kill, false) => "UI/Agents/MissionTypes/Encounter",
            (Kind::Kill, true) => "UI/Agents/MissionTypes/EpicArcEncounter",
            (Kind::Talk, _) => "UI/Agents/MissionTypes/EpicArcTalkToAgent",
            (Kind::Courier, true) => "UI/Agents/MissionTypes/EpicArcCourier",
            (Kind::Courier, false) => "UI/Agents/MissionTypes/Courier",
            (Kind::Trade, true) => "UI/Agents/MissionTypes/EpicArcTrade",
            (Kind::Trade, false) => "UI/Agents/MissionTypes/Trade",
            (Kind::Interaction, _) => "UI/Agents/MissionTypes/EpicArcAgentInteraction",
        }
    }
}

pub struct Mission {
    pub agent_id: i64,
    pub mission_id: i32,
    pub name_id: i64,
    pub briefing_id: i64,
    pub dungeon_id: i32,
    pub faction_id: i64,
    pub state: i32,
    pub system_id: i64,
    pub pos: V3,
    pub reward_isk: i64,
    pub reward_lp: i64,
    /// Frozen authored timed ISK reward, separate from the primary reward and tax threshold.
    pub bonus_isk: i64,
    pub bonus_minutes: i64,
    pub accepted_at: Option<i64>,
    pub kind: Kind,
    /// The epic arc this mission is a step of.
    pub arc_id: Option<i64>,
    /// Where a talk-to-agent or courier mission is handed in (None: the giver).
    pub dest_agent: Option<i64>,
    /// (typeID, quantity) a courier mission carries or a trade mission wants.
    pub cargo: Option<(i32, i32)>,
}

fn bonus_remaining(accepted_at: Option<i64>, minutes: i64, now: i64) -> i64 {
    let duration = minutes * infinity_core::consts::FILETIME_MINUTE;
    accepted_at.map_or(duration, |accepted| (accepted + duration - now).max(0))
}

impl Mission {
    /// Remaining FILETIME duration; the window starts on acceptance, not the offer.
    pub fn bonus_remaining(&self, now: i64) -> i64 {
        bonus_remaining(self.accepted_at, self.bonus_minutes, now)
    }
    pub fn hand_in_agent(&self) -> i64 {
        self.dest_agent.unwrap_or(self.agent_id)
    }
}

#[cfg(test)]
mod tests;
