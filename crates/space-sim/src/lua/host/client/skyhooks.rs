//! Immutable legacy skyhook call scope, captured before invoking content Lua.
//! `skyhooks_rpc.lua` can submit this operation once, but cannot replace the
//! target, arguments or caller with script-controlled data. Durable rules stay
//! in the shared skyhook services; this bridge owns no business state.
use crate::client::Client;
use infinity_service::{call::{Call, CallResult, CallError}, identity::Identity};
pub(crate) struct Invocation<'a> {
    call: Call<'a>,
    identity: Identity,
    user: i64,
}

impl<'a> Invocation<'a> {
    pub(crate) fn capture(c: &Client, call: &Call<'a>) -> Self {
        Self { call: Call { request: call.request, service: call.service, method: call.method, args: call.args, kwargs: call.kwargs,
            bound: call.bound, bind_params: call.bind_params }, identity: Identity::from_session(&c.session), user: c.login.user_id }
    }

    pub(super) async fn run(self, c: &mut Client) -> CallResult {
        let identity = Identity::from_session(&c.session);
        if self.user != c.login.user_id || self.identity.char_id != identity.char_id || self.identity.corp_id != identity.corp_id
            || self.identity.ship_id != identity.ship_id || self.identity.system_id != identity.system_id || self.identity.station_id != identity.station_id {
            return Err(CallError::Internal(anyhow::anyhow!("skyhook invocation identity changed")));
        }
        crate::services::skyhooks::dispatch(c, &self.call).await
    }
}
