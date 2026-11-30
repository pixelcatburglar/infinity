//! `alphaInjectorMgr` cooldown query for the selected character.
//! `eve/client/script/ui/services/skillsvc.py` and the Alpha injector banner
//! consume a FILETIME deadline. The skills mechanic reads persistent cooldowns;
//! full Alpha restrictions are not modelled here.

use infinity_storage::Executor;
use infinity_service::identity::Identity;
use infinity_service::call::{Call, CallResult};
use marshal::Value;

pub async fn dispatch(identity: &Identity, db: &(impl Executor + ?Sized), call: &Call<'_>) -> Option<CallResult> {
    if (call.service, call.method) != ("alphaInjectorMgr", "GetNextAvailableInjection") {
        return None;
    }
    Some(crate::skills::alpha_injections::next(identity, db).await.map(Value::Int))
}
