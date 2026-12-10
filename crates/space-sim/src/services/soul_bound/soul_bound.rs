//! Exact soulBound RPC shapes from `soulBound/client/soul_bound_svc.py`.
//! Preferences persist on the selected character; item transactions are delegated
//! to unbinding. No coercion of integers or strings into Boolean preferences.

use crate::client::Client;
use infinity_core::messages;
use infinity_service::call::{db_err, notify_error, Call, CallResult};
use infinity_storage::dao::characters::soul_bound;
use marshal::Value;

pub(super) async fn dispatch(c: &mut Client, call: &Call<'_>) -> Option<CallResult> {
    if call.service != "soulBound" { return None; }
    if !matches!(call.method, "UnbindItems" | "GetIndustryJobSoulBoundFilterState" | "SetIndustryJobSoulBoundFilterState") { return None; }
    Some(async {
        let character = c.session.int("charid").filter(|id| *id > 0)
            .ok_or_else(|| notify_error(messages::gm::GM_ARGS_NO_CHARACTER))?;
        let invalid = || notify_error(messages::soul_bound::INVALID_REQUEST);
        match call.method {
            "UnbindItems" => {
                let request = super::unbinding::Request::parse(call)?;
                super::unbinding::unbind(c, character, request).await
            }
            "GetIndustryJobSoulBoundFilterState" => {
                if !call.args.is_empty() || !matches!(call.kwargs, Value::Dict(v) if v.is_empty()) { return Err(invalid()); }
                Ok(Value::Bool(soul_bound::industry_filter(&c.db, character).await.map_err(db_err)?))
            }
            "SetIndustryJobSoulBoundFilterState" => {
                let [Value::Bool(value)] = call.args else { return Err(invalid()); };
                if !matches!(call.kwargs, Value::Dict(v) if v.is_empty()) { return Err(invalid()); }
                soul_bound::set_industry_filter(&c.db, character, *value).await.map_err(db_err)?;
                Ok(Value::None)
            }
            _ => unreachable!(),
        }
    }.await)
}
