//! Authored corporation NPC standing rules, compiled once by the content host.
//! Membership and raw values come from game.characters, employment_history and standings;
//! contacts and character skill bonuses never participate in this projection.

/// Closed policy selections supported by the authoritative query engine.
#[derive(Clone, Copy)]
pub enum Membership { CurrentContinuous }
#[derive(Clone, Copy)]
pub enum Values { NonzeroRaw }
#[derive(Clone, Copy)]
pub enum Aggregation { ArithmeticMean }

pub struct Policy {
    pub membership: Membership,
    pub minimum_membership_ticks: i64,
    pub values: Values,
    pub aggregation: Aggregation,
}
