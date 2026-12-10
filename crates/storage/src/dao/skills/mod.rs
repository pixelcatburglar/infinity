//! Shared skill level reads, presence, training, queue, plan and expert-system lifecycle
//! persistence using `game.skills`, `game.skill_queue`, `game.skill_plans` and
//! `game.character_expert_systems`.
//! This DAO has no direct client mirror or wire contract; owning services supply those.
//! Training and expert-system policy, transactions, refusals, notifications and World are
//! caller concerns.

pub mod alpha_injections;
pub mod expert_systems;
pub mod crate_rewards;
pub mod formations;
pub mod history;
pub mod levels;
pub mod plan_milestones;
pub mod plan_progress;
pub mod plan_tracking;
pub mod plans;
pub mod queue;
pub mod selection;
pub mod training;
pub mod trading;
