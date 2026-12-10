//! Closed skill training, augmentation and learning business for characterskills.
//! Uses canonical service skill projections, storage rows and startup SDE data.
//! Live fitting evaluation, actor reconciliation and body custody are supplied by
//! the runtime; no actor state, runner or notification queue is owned here.
mod alpha;
pub mod alpha_injections;
pub mod attributes;
pub mod books;
pub mod brain_items;
pub mod brain_reads;
pub mod body_change;
pub mod completion;
pub mod expert_systems;
pub mod formulas;
pub mod free_points;
pub mod gm;
pub mod history;
pub mod learning;
pub mod purchase;
pub mod rapid_licences;
pub mod requirements;
pub mod respec;
pub mod starting;
pub mod timeline;
pub mod training;
pub mod trading;
pub mod view;
pub mod runtime;
#[cfg(test)] mod tests;
