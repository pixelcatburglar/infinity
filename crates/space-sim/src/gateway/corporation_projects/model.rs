//! Authorized corporation-project gateway DTOs and committed notice payloads.
//! Mirrors goal and corporationgoal public messages; service kernels own privacy.
//! No database, recipient selection or monetary mutations occur here.
use std::collections::BTreeMap;
use crate::lua::content::corporation_projects::model::{Currency, Draft, Duration, Timestamp};
pub(crate) type GoalId = [u8; infinity_core::consts::UUID_LEN];
#[derive(Clone, Debug)]
pub(crate) struct Page { pub size: u32, pub token: String }
#[derive(Clone, Debug)]
pub(crate) enum Request {
    Get(GoalId), Capacity, Create(Draft), Close(GoalId), Delete(GoalId),
    Manual { goal: GoalId, current: u64, new: u64 }, Active(Page),
    Inactive { page: Page, start: Timestamp, duration: Duration }, Mine(Page),
    MySummary(GoalId), Contributors { goal: GoalId, page: Page }, Redeem(GoalId),
}
#[derive(Clone, Debug)]
pub(crate) struct Payment {
    pub asset: GoalId, pub period: i32, pub benefactor: i64,
    pub original: u64, pub remaining: u64, pub unit: Currency,
}
#[derive(Clone, Debug)]
pub(crate) struct GoalSnapshot {
    pub id: GoalId, pub draft: Draft, pub creator: i64, pub corporation: i64,
    pub created: Timestamp, pub finished: Option<Timestamp>, pub state: i32,
    pub current: u64, pub payments: Vec<Payment>, pub annotations: BTreeMap<String, String>,
}
#[derive(Clone, Debug)]
pub(crate) struct Earning { pub total: u64, pub redeemed: u64 }
#[derive(Clone, Debug)]
pub(crate) struct ContributorSummary {
    pub goal: GoalId, pub contributor: i64, pub progress: u64, pub earnings: Vec<Earning>,
}
#[derive(Clone, Debug)]
pub(crate) enum Response {
    Goal(GoalSnapshot), Capacity { count: u32, capacity: u32 }, Created(GoalId),
    Page { ids: Vec<GoalId>, next: String }, Summary(ContributorSummary),
    Contributors { summaries: Vec<ContributorSummary>, next: String }, Empty,
}
#[derive(Clone, Debug)]
pub(crate) enum Notice {
    Created { goal: GoalSnapshot }, Deleted { goal: GoalId },
    Closed { goal: GoalId, closer: i64 }, Completed { goal: GoalId },
    Progressed { goal: GoalId, current_progress: u64 }, Expired { goal: GoalId },
    Redeemed { goal: GoalId, quantity: u64 },
    Contributed { timestamp: Timestamp, contributor: i64, goal: GoalId, previous_progress: u64, current_progress: u64 },
}
