//! Typed game events delivered after successful operations, including historical
//! resource snapshots. These describe server operations rather than a client API;
//! they contain no live client context or database handles.

use mlua::{Lua, Table};

pub(crate) mod resources;
pub(crate) mod combat;
pub(crate) mod goals;
mod fields;
pub(crate) mod movement;
pub(crate) mod operations;
pub(crate) mod achievements;
use combat::{AcceptedOwner, CombatEntity, CombatInterval, CombatSlice, ConflictKind, HpLayer, KillParticipant, LossValuation, SettlementId};
use resources::{HackKind, MiningSlice};
use infinity_core::binary_amount::BinaryAmount;
use infinity_service::facts::{FactContext, LoyaltyReason, MarketFillDetails, ReprocessedInput, IndustryOutput, MissionCompletionDetails, SiteKind};

#[derive(Copy, Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ModuleCycleOutcome {
    Completed,
    TargetLost,
    OutOfCapacitor,
    CargoFull,
}

impl mlua::IntoLua for ModuleCycleOutcome {
    fn into_lua(self, lua: &Lua) -> mlua::Result<mlua::Value> {
        let value = match self {
            Self::Completed => "completed",
            Self::TargetLost => "target_lost",
            Self::OutOfCapacitor => "out_of_capacitor",
            Self::CargoFull => "cargo_full",
        };
        Ok(mlua::Value::String(lua.create_string(value)?))
    }
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
pub enum GameEvent {
    CharacterSelected { user_id: i64, char_id: i64 },
    CharacterLoggedOff { user_id: i64, char_id: i64 },
    Undocked { char_id: i64, ship_id: i64, station_id: i64, system_id: i64 },
    Docked { char_id: i64, ship_id: i64, station_id: i64, system_id: i64 },
    Jumped { char_id: i64, ship_id: i64, from_system_id: i64, to_system_id: i64 },
    ShipLost { char_id: i64, ship_id: i64, type_id: i32, system_id: i64 },
    NpcKilled { char_id: i64, npc_id: i64, type_id: i32, system_id: i64 },
    ItemsMoved { char_id: i64, item_id: i64, from_location_id: i64, to_location_id: i64, quantity: i64 },
    WalletChanged { owner_id: i64, account_key: i32, balance: infinity_core::isk::IskAmount, delta: infinity_core::isk::IskAmount },
    SkillTrained { char_id: i64, type_id: i32, level: i32 },
    SkillStateChanged { char_id: i64 },
    MarketOrderPlaced { char_id: i64, order_id: i64, type_id: i32, quantity: i64, price: infinity_core::isk::IskAmount, is_buy: bool },
    MarketOrderFilled { order_id: i64, buyer_id: i64, seller_id: i64, type_id: i32, quantity: i64, price: infinity_core::isk::IskAmount, #[serde(default, skip_serializing_if = "Option::is_none")] details: Option<MarketFillDetails> },
    MissionAccepted { char_id: i64, agent_id: i64, mission_id: i32 },
    MissionCompleted { char_id: i64, agent_id: i64, mission_id: i32, #[serde(default, skip_serializing_if = "Option::is_none")] details: Option<MissionCompletionDetails> },
    BallparkBound { char_id: i64, system_id: i64 },
    Targeted { char_id: i64, by_ball_id: i64, system_id: i64 },
    Damaged { char_id: i64, ship_id: i64, attacker_ball_id: i64, system_id: i64 },
    ModuleCycleEnded { char_id: i64, module_item_id: i64, effect_id: i64, outcome: ModuleCycleOutcome },
    WarpArrived { char_id: i64, system_id: i64 },
    WarpCompleted { char_id: i64, ship_id: i64, ship_type_id: i32, system_id: i64, occurred_at: i64, context: FactContext },
    ModuleFitted { char_id: i64, ship_id: i64, item_id: i64, type_id: i32, slot_flag: i32 },
    ChargesLoaded { char_id: i64, ship_id: i64, module_id: i64, type_id: i32, quantity: i64 },
    ShipBoarded { char_id: i64, ship_id: i64, type_id: i32 },
    AgentConversationStarted { char_id: i64, agent_id: i64 },
    AgentMissionRequested { char_id: i64, agent_id: i64, mission_id: i64 },
    ConversationInvited { char_id: i64, conversation_id: String, invitee_id: i64 },
    SkillTrainingStarted { char_id: i64, type_id: i32, level: i32, occurred_at: i64 },
    SkillInjected { char_id: i64, type_id: i32, occurred_at: i64 },
    CorporationJoined { char_id: i64, corporation_id: i64, occurred_at: i64 },
    MailSent { char_id: i64, message_id: i64, occurred_at: i64 },
    ContactAdded { char_id: i64, contact_id: i64, occurred_at: i64 },
    ItemsReprocessed { char_id: i64, operation_id: i64, had_ore: bool, occurred_at: i64, #[serde(default, skip_serializing_if = "Vec::is_empty")] inputs: Vec<ReprocessedInput> },
    StargateJumped { char_id: i64, ship_id: i64, from_system_id: i64, to_system_id: i64, occurred_at: i64, #[serde(default, skip_serializing_if = "Option::is_none")] gate_id: Option<i64> },
    WormholeEntered { char_id: i64, ship_id: i64, wormhole_id: i64, from_system_id: i64, to_system_id: i64, occurred_at: i64 },
    DistributionSiteEntered { char_id: i64, site_id: i64, system_id: i64, occurred_at: i64 },
    MiningCyclesCompleted { char_id: i64, cycle_count: i64, occurred_at: i64 },
    MiningLaserActivated { char_id: i64, ship_id: i64, module_id: i64, activation_count: i64, occurred_at: i64 },
    OreMined { char_id: i64, ore_type: i32, context: FactContext, slices: Vec<MiningSlice> },
    GasHarvested { char_id: i64, gas_type: i32, context: FactContext, slices: Vec<MiningSlice> },
    ManufacturingInstalled { char_id: i64, job_id: i64, owner_id: i64, owner_is_corporation: bool, product_type: i32, runs: i32, scheduled_quantity: i64, facility_id: i64, occurred_at: i64, context: FactContext },
    ManufacturingDelivered { char_id: i64, installer_id: i64, job_id: i64, owner_id: i64, owner_is_corporation: bool, product_type: i32, quantity: i64, facility_id: i64, output_location_id: i64, occurred_at: i64, context: FactContext },
    SignatureResolved { char_id: i64, site_id: i64, signature_id: String, signature_type: i64, archetype: Option<i64>, dungeon_type: Option<i64>, occurred_at: i64, context: FactContext },
    WreckSalvaged { char_id: i64, wreck_id: i64, wreck_type: i32, occurred_at: i64, context: FactContext },
    ContainerHacked { char_id: i64, container_id: i64, container_type: i32, site_id: i64, archetype: Option<i64>, hack_kind: HackKind, occurred_at: i64, context: FactContext },
    LoyaltyPointsEarned { char_id: i64, issuer_id: i64, amount: i64, reason: LoyaltyReason, occurred_at: i64, context: FactContext },
    CombatActionsApplied { char_id: Option<i64>, context: FactContext, source: CombatEntity, target: CombatEntity, module_id: Option<i64>, weapon_type_id: Option<i32>, effect_id: Option<i64>, action_kind: combat::CombatActionKind, slice: u64, qualification_epoch: u64, boundary_at: i64, actions: Vec<combat::CombatAction> },
    DamageApplied { char_id: Option<i64>, context: FactContext, source: CombatEntity, target: CombatEntity, module_id: Option<i64>, weapon_type_id: Option<i32>, effect_id: Option<i64>, layer: HpLayer, slices: Vec<CombatSlice> },
    RemoteRepairApplied { char_id: Option<i64>, context: FactContext, source: CombatEntity, target: CombatEntity, module_id: Option<i64>, effect_id: Option<i64>, layer: HpLayer, slices: Vec<CombatSlice> },
    WarpScrambleApplied { char_id: Option<i64>, context: FactContext, source: CombatEntity, target: CombatEntity, module_id: Option<i64>, effect_id: Option<i64>, slices: Vec<CombatSlice>, intervals: Vec<CombatInterval> },
    NpcDestroyed { death_id: String, spawn_generation: u64, npc: CombatEntity, system_id: i64, killer_id: Option<i64>, killer: Option<CombatEntity>, context: FactContext, occurred_at: i64, base_bounty: BinaryAmount, static_version: Option<String> },
    LossSettled { char_id: i64, loss_id: i64, killmail_id: i64, victim: CombatEntity, context: FactContext, occurred_at: i64, final_blow: Option<CombatEntity>, participants: Vec<KillParticipant>, conflict: ConflictKind, valuation: LossValuation },
    PlayerKillCredited { char_id: i64, loss_id: i64, killmail_id: i64, attacker: CombatEntity, victim: CombatEntity, final_blow: bool, damage: BinaryAmount, context: FactContext, occurred_at: i64 },
    CrimeAccepted { char_id: i64, context: FactContext, source: CombatEntity, target: CombatEntity, module_id: Option<i64>, weapon_type_id: Option<i32>, effect_id: Option<i64>, settlement: SettlementId, aggressor: i64, target_owner: AcceptedOwner, occurred_at: i64, system_id: i64, region_id: Option<i64>, penalty: f64, right_expiry: Option<i64> },
    DailyGoalCompleted { char_id: i64, goal_id: String, category: goals::GoalCategory, period: goals::GoalPeriod, period_start: i64, period_end: i64, paid: bool, reason: infinity_service::facts::CompletionReason, occurred_at: i64, context: FactContext },
    EverMarksEarned { char_id: i64, goal_id: String, reward_index: i32, asset_id: String, issuer_id: i64, amount: i64, reason: goals::EverMarkReason, occurred_at: i64, context: FactContext },
    IndustryJobCompleted { char_id: i64, delivered_by: i64, job_id: i64, owner_id: i64, activity_id: i32, successful_runs: i64, outputs: Vec<IndustryOutput>, occurred_at: i64, context: FactContext },
    EpicArcCompleted { char_id: i64, arc_id: i64, faction_id: Option<i64>, occurred_at: i64 },
    ExplorationSiteEntered { char_id: i64, site_id: i64, dungeon_type: i64, archetype: Option<i64>, system_id: i64, occurred_at: i64 },
    ExplorationSiteCompleted { site_id: i64, dungeon_type: i64, archetype: Option<i64>, kind: SiteKind, participants: Vec<i64>, system_id: i64, occurred_at: i64 },
    DuelAccepted { duel_id: String, challenger_id: i64, challenged_id: i64, challenge_expires_at: i64, engagement_expires_at: i64, occurred_at: i64 },
    AbyssalRunCompleted { char_id: i64, run_id: i64, mode_id: i64, tier: i64, weather: i64, occurred_at: i64 },
}

macro_rules! events {
    ($($variant:ident { $($field:ident),* }),* $(,)?) => {
        impl GameEvent {
            pub fn kind(&self) -> &'static str {
                match self { $(Self::$variant { .. } => stringify!($variant),)* other => combat::kind(other).or_else(|| goals::kind(other)).unwrap_or_else(|| resources::kind(other)) }
            }

            pub fn to_lua(&self, lua: &Lua) -> mlua::Result<Table> {
                let table = lua.create_table()?;
                table.set("kind", self.kind())?;
                // The event discriminator owns `kind`; a site's classification is `site_kind` in Lua.
                match self { $(Self::$variant { $($field),* } => { $(fields::set_field(lua, &table, if stringify!($field) == "kind" { "site_kind" } else { stringify!($field) }, $field)?;)* },)* other if combat::kind(other).is_some() => combat::encode_lua(other, lua, &table)?, other if goals::kind(other).is_some() => goals::encode_lua(other, lua, &table)?, other => resources::encode_lua(other, lua, &table)? }
                Ok(table)
            }
        }

        pub(super) fn known_kind(kind: &str) -> bool {
            matches!(kind, $(stringify!($variant))|*) || resources::known_kind(kind) || combat::known_kind(kind) || goals::known_kind(kind)
        }
    };
}

events! {
    CharacterSelected { user_id, char_id }, CharacterLoggedOff { user_id, char_id },
    Undocked { char_id, ship_id, station_id, system_id }, Docked { char_id, ship_id, station_id, system_id },
    Jumped { char_id, ship_id, from_system_id, to_system_id }, ShipLost { char_id, ship_id, type_id, system_id },
    NpcKilled { char_id, npc_id, type_id, system_id }, ItemsMoved { char_id, item_id, from_location_id, to_location_id, quantity },
    WalletChanged { owner_id, account_key, balance, delta }, SkillTrained { char_id, type_id, level },
    SkillStateChanged { char_id },
    MarketOrderPlaced { char_id, order_id, type_id, quantity, price, is_buy },
    MarketOrderFilled { order_id, buyer_id, seller_id, type_id, quantity, price, details },
    MissionAccepted { char_id, agent_id, mission_id }, MissionCompleted { char_id, agent_id, mission_id, details },
    BallparkBound { char_id, system_id },
    Targeted { char_id, by_ball_id, system_id },
    Damaged { char_id, ship_id, attacker_ball_id, system_id },
    ModuleCycleEnded { char_id, module_item_id, effect_id, outcome },
    WarpArrived { char_id, system_id },
    WarpCompleted { char_id, ship_id, ship_type_id, system_id, occurred_at, context },
    ModuleFitted { char_id, ship_id, item_id, type_id, slot_flag },
    ChargesLoaded { char_id, ship_id, module_id, type_id, quantity },
    ShipBoarded { char_id, ship_id, type_id },
    AgentConversationStarted { char_id, agent_id },
    AgentMissionRequested { char_id, agent_id, mission_id },
    ConversationInvited { char_id, conversation_id, invitee_id },
    SkillTrainingStarted { char_id, type_id, level, occurred_at },
    SkillInjected { char_id, type_id, occurred_at },
    CorporationJoined { char_id, corporation_id, occurred_at },
    MailSent { char_id, message_id, occurred_at },
    ContactAdded { char_id, contact_id, occurred_at },
    ItemsReprocessed { char_id, operation_id, had_ore, occurred_at, inputs },
    StargateJumped { char_id, ship_id, from_system_id, to_system_id, occurred_at, gate_id },
    WormholeEntered { char_id, ship_id, wormhole_id, from_system_id, to_system_id, occurred_at },
    DistributionSiteEntered { char_id, site_id, system_id, occurred_at },
    MiningCyclesCompleted { char_id, cycle_count, occurred_at },
    MiningLaserActivated { char_id, ship_id, module_id, activation_count, occurred_at },
    IndustryJobCompleted { char_id, delivered_by, job_id, owner_id, activity_id, successful_runs, outputs, occurred_at, context },
    EpicArcCompleted { char_id, arc_id, faction_id, occurred_at },
    ExplorationSiteEntered { char_id, site_id, dungeon_type, archetype, system_id, occurred_at },
    ExplorationSiteCompleted { site_id, dungeon_type, archetype, kind, participants, system_id, occurred_at },
    DuelAccepted { duel_id, challenger_id, challenged_id, challenge_expires_at, engagement_expires_at, occurred_at },
    AbyssalRunCompleted { char_id, run_id, mode_id, tier, weather, occurred_at },
}

#[cfg(all(test, feature = "tests-lua"))]
mod tests;
