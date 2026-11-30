//! Immutable historical resource context. Runtime Lua serialization remains with the consumer.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum FactOrigin { Natural, Gm, Qa }
impl FactOrigin {
    pub fn as_str(self) -> &'static str {
        match self { Self::Natural => "natural", Self::Gm => "gm", Self::Qa => "qa" }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub struct FactContext {
    pub corporation_id: Option<i64>, pub alliance_id: Option<i64>, pub faction_id: Option<i64>,
    pub ship_id: Option<i64>, pub ship_type_id: Option<i32>, pub system_id: Option<i64>,
    pub station_id: Option<i64>, pub origin: FactOrigin,
}

/// Historical cause of a loyalty-point mutation, retained in serialized resource facts.
#[derive(Copy, Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum LoyaltyReason { MissionReward, GmAdjustment, StorePurchase, ChipExchange, DailyReward, DailyCompletion }

/// Historical daily-goal completion cause; serialized variant names are durable.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum CompletionReason { Natural, Paid, Qa, Derived }
