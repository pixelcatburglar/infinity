//! Account clone-grade authority and Alpha training/fitting transitions; no subscription commerce.
//! Client query semantics follow `omega/client/clone_grade_svc.py`; authority,
//! audit and durable deadlines use `game.account_clone_grades`,
//! `game.account_clone_grade_audit` and `game.jobs`.
//! The client sends the same GetCloneGrade request for with- and without-grace queries,
//! so it receives the effective grade including grace. GetSubscriptionTime is Unix
//! nanoseconds despite a conflicting client FILETIME subtraction.

use crate::client::Client;
use infinity_service::call::{Call, CallResult};

pub(crate) mod management;
pub mod deadlines;
mod training;

pub(crate) async fn dispatch(c: &mut Client, call: &Call<'_>) -> Option<CallResult> {
    match call.service {
        "subscriptionMgr" => infinity_social::subscriptions::subscription_mgr::dispatch(&c.db, c.login.user_id, call).await,
        "alphaInjectorMgr" => infinity_social::subscriptions::alpha_injector_mgr::dispatch(&infinity_service::identity::Identity::from_session(&c.session), &c.db, call).await,
        _ => None,
    }
}

#[cfg(all(test, feature = "tests-skills"))] mod tests;
