//! `subscriptionMgr` clone-grade and subscription-expiry queries.
//! `omega/client/clone_grade_svc.py` uses the same grade RPC for both with- and
//! without-grace queries, so the result includes grace. Expiry is Unix nanoseconds,
//! although one client time-left calculation subtracts FILETIME from it.
//! Reads `game.account_clone_grades`; subscription commerce is not implemented.

use infinity_storage::Executor;
use infinity_core::time::filetime_now;
use infinity_storage::dao::accounts::subscriptions as dao;
use infinity_service::call::{Call, CallResult};
use marshal::Value;

use infinity_service::subscriptions as rules;

pub async fn dispatch(db: &(impl Executor + ?Sized), user: i64, call: &Call<'_>) -> Option<CallResult> {
    if !matches!((call.service, call.method),
        ("subscriptionMgr", "GetCloneGrade" | "GetSubscriptionTime")) {
        return None;
    }
    Some(async {
        let row = dao::by_user(db, user).await?;
        let now = filetime_now();
        match call.method {
            "GetCloneGrade" => Ok(Value::Int(i64::from(rules::effective_grade(&row, now)))),
            "GetSubscriptionTime" => Ok(Value::Int(rules::subscription_time(&row, now)?)),
            _ => unreachable!(),
        }
    }.await)
}
