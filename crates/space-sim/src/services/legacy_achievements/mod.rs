//! Legacy integer-ID task authority, separate from gateway UUID achievements.
//! Mirrors monolith_task_tracker/client/monolithTaskTrackerSvc.py. State and
//! counters use game.legacy_achievement_states/statistics; policy is the immutable
//! Sde legacy projection compiled at startup. No rewards, resets or UUID bridge.
//! Disabled definitions accept client statistics but never complete. Empty AND
//! conditions follow Task.IsAchievementFulfilled and are fulfilled vacuously.

pub mod progress;
mod state;
mod source;
mod monolith_task_tracker_mgr;

pub(super) async fn dispatch(c: &mut crate::client::Client, call: &infinity_service::call::Call<'_>) -> Option<infinity_service::call::CallResult> {
    monolith_task_tracker_mgr::dispatch(c, call).await
}


#[cfg(all(test, feature = "tests-services"))]
mod tests;
