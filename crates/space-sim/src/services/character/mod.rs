//! Character-scoped services once in game, including paperdolls, assets, repairs and private notes.
//! Client paths include `charMgr`, `paperDollServer`, `repairSvc` and related services.
//! Data comes from character and item DAOs and the SDE; unmodelled systems return empty answers.
use infinity_service::call::{Call, CallResult};
use crate::client::Client;
#[cfg(all(test, feature = "tests-services"))]
use infinity_service::call::db_err;
use marshal::Value;

mod runtime;
mod settings;
pub(crate) mod profile_updates;
#[cfg(all(test, feature = "tests-services"))]
#[path = "repair_svc/tests.rs"] mod repair_tests;
pub(super) mod home_station;
pub(crate) mod npc_control;
mod station;
#[cfg(all(test, feature = "tests-services"))]
#[path = "creation/tests.rs"] mod creation_tests;
#[cfg(all(test, feature = "tests-services"))]
#[path = "contacts/tests.rs"] mod contacts_tests;
#[cfg(all(test, feature = "tests-services"))]
#[path = "read_models/tests.rs"] mod read_models_tests;
#[cfg(all(test, feature = "tests-services"))]
#[path = "tests/profile/mod.rs"] mod profile_tests;

fn char_id(c: &Client) -> i64 { c.session.int("charid").unwrap_or(0) }

pub async fn dispatch(c: &mut Client, call: &Call<'_>) -> Option<CallResult> {
    if let Some(result) = settings::dispatch(c, call).await { return Some(result); }
    if let Some(result) = home_station::dispatch(c, call).await { return Some(result); }
    if let Some(result) = station::dispatch(c, call).await { return Some(result); }
    if (call.service, call.method) == ("charMgr", "ListServiceLifeDamage") {
        // inventorycommon.const.containerGlobal, in the character inventory bind.
        const CONTAINER_GLOBAL: i64 = 10002;
        let me = char_id(c);
        let params = call.bind_params.and_then(|v| v.items());
        let valid = call.bound && params.is_some_and(|p| {
            p.len() == 2 && p[0].as_int() == Some(me) && p[1].as_int() == Some(CONTAINER_GLOBAL)
        });
        let flag = call.kwargs.get("flag").or_else(|| call.args.first());
        return Some(if me <= 0 || !valid || flag.is_some_and(|v| !v.is_none()) {
            Err(infinity_service::call::notify_error(infinity_core::messages::ITEM_NOT_AT_ORIGINAL_LOCATION))
        } else {
            crate::services::repairable_ship::service_life::global(&c.db, &c.sde, me).await
        });
    }
    let context = infinity_social::character::runtime::Context {
        db: &c.db, sde: &c.sde, session: &c.session, runtime: &*c.world, user_id: c.login.user_id,
    };
    if (call.service, call.method) == ("charMgr", "Rename") {
        let name = match call.args {
            [name] => name.as_text(),
            _ => None,
        };
        let Some(name) = name else {
            return Some(Err(infinity_service::call::notify_error(
                infinity_core::messages::character_profile::INVALID_PROFILE_INPUT,
            )));
        };
        let observers = c.world.online_pilots();
        let result = infinity_social::character::rename::rename(&context, &name, &observers).await;
        return Some(match result {
            Ok(update) => {
                profile_updates::apply(c, &update);
                Ok(Value::None)
            }
            Err(error) => Err(error),
        });
    }
    infinity_social::character::dispatch(&context, call).await
}
