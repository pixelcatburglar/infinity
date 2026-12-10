//! Public gateway: the gRPC (HTTP/2, plaintext) service the client's native
//! `eve_public_grpc_client` talks to for newer features (wallet, map, corps,
//! goals, campaigns...). Point the client at it with
//! `EVE_PUBLIC_GATEWAY_ADDRESS=host:port` (publicGateway/grpc/connectionConfig.py).
//!
//! Services (eve_public/gateway.proto), all bidirectional streams:
//! * `Requests.Send`: `eve_public.Request` -> `eve_public.Response`, correlated by uuid
//! * `Notices.Consume`: server pushes `eve_public.Notice`
//! * `Events.Publish`: client telemetry, decoded when known and unclaimed
//!
//! Payloads are `google.protobuf.Any`; they are decoded with the client's own
//! descriptors (extracted by tools/extract_protos.py) through prost-reflect.
//! Responses use embedded protobuf descriptors, server CDN content and DAO data;
//! notice delivery uses World to resolve current pilots and has no durable replay.
//! Descriptors are validated before database startup. Unclaimed requests retain
//! default responses; valid Events are unclaimed, and career content is not complete.

pub(crate) mod achievements;
mod career_goals;
pub(crate) mod character_titles;
mod characters;
mod content;
mod context;
pub(crate) mod daily_goals;
pub(crate) mod corporation_projects;
pub(crate) mod freelance_projects;
pub(crate) mod error;
mod events;
mod fallback;
pub(crate) mod handlers;
mod insurgency;
pub(crate) mod message;
pub(crate) mod notices;
pub(crate) mod plex;
mod requests;
pub(crate) mod ship_cosmetics;
mod skill_plans;
pub(crate) mod sov_resources;
pub(crate) mod skyhooks;
pub(crate) mod mercenary_dens;
pub(crate) mod workforce;
pub(crate) mod sov_upgrades;
pub(crate) mod sov_fuel;
mod space_content;
mod transport;

#[cfg(all(test, any(feature = "tests-social", feature = "tests-content", feature = "tests-economy", feature = "tests-gateway", feature = "tests-lua", feature = "tests-ships", feature = "tests-space")))] pub(crate) mod tests;

use crate::{db::Db, space::World};
use infinity_config::Config;
use anyhow::Result;
use std::sync::Arc;

/// Who sent a request.
#[derive(Clone, Debug, Default)]
pub struct Caller {
    pub user_id: Option<i64>,
    pub character_id: Option<i64>,
}

pub struct Gateway {
    pub db: Db,
    pub world: Arc<World>,
    pub config: Arc<Config>,
    pub(crate) notice_hub: notices::NoticeHub,
}
impl Gateway {
    pub fn new(db: Db, world: Arc<World>, config: Arc<Config>) -> Arc<Gateway> {
        Arc::new(Gateway { db, world: world.clone(), config, notice_hub: world.notice_hub() })
    }
}



pub fn validate() -> Result<()> {
    handlers::validate()?;
    daily_goals::validate()?;
    corporation_projects::validate()?;
    freelance_projects::validate()?;
    sov_resources::validate()?;
    skyhooks::validate()?;
    mercenary_dens::validate()?;
    workforce::validate()?;
    sov_upgrades::validate()?;
    sov_fuel::validate()?;
    anyhow::ensure!(message::message("eve_public.Event").is_some(), "missing event descriptor eve_public.Event");
    Ok(())
}

/// Descriptor count for the host's listener-ready diagnostic.
pub fn message_count() -> usize {
    message::pool().all_messages().count()
}

/// Run one admitted gateway socket; the host owns its admission slot.
pub async fn connection(sock: tokio::net::TcpStream, gw: Arc<Gateway>) -> Result<()> {
    transport::connection(sock, gw).await
}
