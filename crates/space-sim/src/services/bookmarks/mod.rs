//! Bookmark transport resources and live actor/scan adapters.
//! Closed folder ACLs, persistence, projection and navigation authority live in infinity-social.
//! Live bookmarks sample the actual system actor; scan bookmarks use the exploration runtime.
pub(crate) mod beyonce;
use crate::{client::Client, db::Db, space::World};
use infinity_service::call::{Call, CallResult};
use infinity_social::mail::runtime::Context;

fn context(c: &Client) -> Context<'_, Db, World> {
    Context { db: &c.db, sde: c.world.sde(), session: &c.session, runtime: c.world.as_ref(), user_id: c.login.user_id }
}

pub async fn dispatch(c: &mut Client, call: &Call<'_>) -> Option<CallResult> {
    infinity_social::bookmarks::dispatch(&context(c), call).await
}

#[cfg(all(test, feature = "tests-social"))]
mod tests;
