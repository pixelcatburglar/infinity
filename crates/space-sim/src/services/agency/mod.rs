//! Agency and corporation service routing for `fwCharacterEnlistmentMgr`
//! and `roguelikeMgr`, including enlistment client calls.
//! Reads game corporation whitelists through its service leaves.
//! Roguelike runs are not modelled.

#[cfg(all(test, feature = "tests-content"))]
#[path = "fw_character_enlistment_mgr/tests.rs"]
mod tests;

use infinity_service::call::{Call, CallResult};
use crate::client::Client;

pub async fn dispatch(c: &mut Client, call: &Call<'_>) -> Option<CallResult> {
    match call.service {
        "fwCharacterEnlistmentMgr" => {
            let context = infinity_social::mail::runtime::Context { db: &c.db, sde: &c.sde, session: &c.session, runtime: c.world.as_ref(), user_id: c.login.user_id };
            infinity_social::agency::fw_character_enlistment_mgr::dispatch(&context, call).await
        }
        "roguelikeMgr" if call.method == "CallExploreRequested" => {
            let response = infinity_social::agency::roguelike_mgr::exploration_response(c.login.user_id);
            c.notify("OnExploreResponsed", vec![response]);
            Some(Ok(marshal::Value::None))
        }
        _ => None,
    }
}
