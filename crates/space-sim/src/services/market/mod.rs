//! Market RPC capture and scheduler registration adapters.
//! Book policy, settlement and the single economic lock belong to infinity_economy.
use crate::client::Client;
use infinity_service::call::{Call, CallResult};

pub(crate) mod lifecycle;

pub async fn dispatch(c: &mut Client, call: &Call<'_>) -> Option<CallResult> {
    infinity_economy::market::dispatch(&infinity_economy::market::RequestContext {
        db: &c.db, world: &*c.world, sde: &c.sde, session: &c.session,
    }, call).await
}

#[cfg(all(test, feature = "tests-economy"))]
mod tests;
#[cfg(all(test, feature = "tests-economy"))]
#[path = "trading/tests.rs"]
mod trading_tests;
