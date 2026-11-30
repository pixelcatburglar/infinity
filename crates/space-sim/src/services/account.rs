//! Account RPC capture and committed notification dispatch.
//! Business rules and wire projections live in infinity_economy::account.
use crate::{client::Client, db::outbox::{Outbox, dispatch_world}};
use infinity_service::call::{Call, CallResult};

pub async fn dispatch(c: &mut Client, call: &Call<'_>) -> Option<CallResult> {
    if call.service != "account" { return None; }
    let world = &*c.world;
    infinity_economy::account::dispatch::<_, Outbox, _, _>(
        &c.db, &c.sde, c.session.int("charid").unwrap_or(0),
        c.session.int("corpid").unwrap_or(0), c.session.int("corpAccountKey"),
        c.login.user_id, call,
        |value, outbox| std::future::ready(dispatch_world(value, outbox, world)),
    ).await
}

#[cfg(all(test, feature = "tests-services"))]
mod tests;
