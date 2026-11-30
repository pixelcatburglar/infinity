//! Crate preview runtime reachability adapters for the client crate controller.
use crate::{client::Client, services::inventory::reachability::{Endpoint, Reachability}};
use infinity_service::{call::CallResult, identity::Identity};

pub(super) async fn directory(c: &Client, type_id: i32, custom: bool, identity: &Identity) -> CallResult {
    infinity_economy::crates::catalogue::directory(&c.db, &c.sde, type_id, custom, identity).await
}
pub(super) async fn instance(c: &Client, item_id: i64, custom: bool) -> CallResult {
    let identity = Identity::from_session(&c.session);
    if identity.char_id == 0 { return Err(super::invalid_source()); }
    let _guard = infinity_economy::market::lock().await;
    let item = infinity_economy::crates::catalogue::instance_item(&c.db, &c.sde, &identity, item_id).await?;
    let endpoint = Endpoint { location: item.location_id, flag: item.flag_id };
    let reach = Reachability::capture(&identity, &c.db, &c.world, c.session.int("solarsystemid"), &[endpoint]).await?;
    reach.check(&c.db, &c.sde, endpoint).await?;
    directory(c, item.type_id, custom, &identity).await
}
