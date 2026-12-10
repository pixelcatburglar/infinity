//! Routing for permanent item-filter, broadcast and overview snapshots. Client callers include
//! `sharedSettings/util.py:GetDataFromSettingKey` and
//! `eve/client/script/ui/shared/inventory/filterSvc.py:OnFilterDragged`.
//! Data lives in `game.shared_setting_links`; revocation, expiry and private access
//! are not implemented.
mod codec;
mod shared_settings_mgr;
mod overview_preset_mgr;

use infinity_storage::Executor;
use infinity_service::call::{Call, CallResult};

/// `sharedSettings/constants.py:SHARED_SETTING_ITEMS`.
const ITEMS: i32 = 2;
/// `sharedSettings/constants.py:SHARED_SETTING_BROADCAST`.
const BROADCAST: i32 = 3;
fn sequence(value: &marshal::Value) -> Option<&[marshal::Value]> {
    match value { marshal::Value::List(values) | marshal::Value::Tuple(values) => Some(values), _ => None }
}

fn invalid() -> infinity_service::call::CallError {
    infinity_service::call::notify_error(infinity_core::messages::settings_sharing::INVALID)
}


pub async fn dispatch(db: &(impl Executor + ?Sized), user_id: i64, call: &Call<'_>) -> Option<CallResult> {
    match call.service {
        "sharedSettingsMgr" => shared_settings_mgr::dispatch(db, user_id, call).await,
        "overviewPresetMgr" => overview_preset_mgr::dispatch(db, user_id, call).await,
        _ => None,
    }
}
