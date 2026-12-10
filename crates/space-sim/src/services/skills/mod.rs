//! Skill service routing and shared mechanics, mirroring characterskills/util.py.
//! Submodules use game.skills, game.skill_queue, game.characters, game.items,
//! game.item_attributes and game.jobs with startup SDE data. Training and timed
//! augmentations are durable; legacy boosters without timing have no known expiry.
//! Station clone custody preserves implants per body; boosters remain on the current body.
use infinity_service::call::{Call, CallResult};
use crate::client::Client;
pub(crate) mod alpha_injections;
pub(crate) mod attributes;
pub(crate) mod brain_items;
pub(crate) mod body_change;
mod runtime;
mod non_diminishing_injection_mgr;
mod skill_mgr2;
mod skill_handler;
pub(crate) mod training;
pub mod completion;
pub(crate) mod gm;
mod free_points;
mod rapid_licences;
pub(crate) mod books;
mod purchase;
pub(crate) mod expert_systems;
mod trading;
pub(crate) mod respec;

/// Internal bound-object name for skillMgr2.GetMySkillHandler.
pub const SKILL_HANDLER: &str = "skillHandler";

pub async fn dispatch(c: &mut Client, call: &Call<'_>) -> Option<CallResult> {
    if call.service == "skillMgr2" { skill_mgr2::dispatch(c, call).await }
    else if let Some(result) = non_diminishing_injection_mgr::dispatch(c, call).await { Some(result) }
    else { skill_handler::dispatch(c, call).await }
}
#[cfg(all(test, feature = "tests-skills"))]
#[path = "view/tests.rs"]
mod view_tests;
#[cfg(all(test, feature = "tests-skills"))]
#[path = "history/tests.rs"]
mod history_tests;
#[cfg(all(test, feature = "tests-skills"))]
#[path = "brain_reads/tests.rs"]
mod brain_reads_tests;
#[cfg(all(test, feature = "tests-skills"))]
#[path = "timeline/tests.rs"]
mod timeline_tests;
#[cfg(all(test, feature = "tests-skills"))]
#[path = "requirements/tests.rs"]
mod requirements_tests;
#[cfg(all(test, feature = "tests-skills"))]
#[path = "starting/tests.rs"]
mod starting_tests;
