//! Ordinary three-room Abyss authored content, compiled once in the shared registry.
//! Client contracts are `abyss/game_mode.py` and `abyssal_npc_spawn_tool.py`.
//! Definitions reference loaded SDE types/dogma/dungeons/type lists; sampled runs
//! retain only their fixed plan. PvP, Brawl and Roguelike are not supported.
//! Root costs are scheduling points, never combat multipliers: the base Overmind
//! and Drifter battleship cost twelve; their stronger tier-upgrade alternatives
//! cost twenty. All private probabilities are explicitly server-authored.
//! Root rings are raised and widened to clear real conduit/pylon/suppressor
//! collision spheres and the fixed Vila child offsets; metadata IDs and all
//! fifteen rotations remain intact. Publication proves every possible roster
//! cardinality against retained real radii, not only a randomly sampled plan.
pub(crate) mod model;
pub(crate) mod compile;
pub(crate) mod generator;
pub(crate) mod report;
mod geometry;
pub(crate) const NAMESPACE:&str="abyssal";
pub(crate) const COMPILER_IDENTITY:&str="abyssal-authored-v1";
#[cfg(all(test,feature="tests-lua"))]
mod tests;
