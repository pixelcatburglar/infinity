//! Host-owned gateway and chat listeners and their admission policies.
//! Protocol execution lives in the runtime; the host binds sockets and retains
//! auxiliary admission slots through connection cleanup. Policies are bounded
//! process-local state and do not coordinate listeners across processes.

use crate::admission::{self, Admission};
use anyhow::Result;
use infinity_space_sim::{chat::Hub, gateway::Gateway};
use std::{sync::Arc, time::{Duration, Instant}};
use tokio::net::TcpListener;
use tracing::{debug, info};

/// Server policy: simultaneous connections for each auxiliary listener.
const MAX_CONNECTIONS: usize = 256;
/// Server policy: simultaneous connections per source for each auxiliary listener.
const MAX_CONNECTIONS_PER_ADDRESS: usize = 16;
/// Server policy: bound on completing chat authentication after accept.
const CHAT_AUTH_TIMEOUT_SECS: u64 = 30;

pub(crate) async fn gateway(bind: String, gw: Arc<Gateway>) -> Result<()> {
    let listener = TcpListener::bind(&bind).await?;
    info!(target: "infinity_server::gateway", "public gateway (gRPC) listening on {bind}; {} message types loaded", infinity_space_sim::gateway::message_count());
    let gate = Admission::new(MAX_CONNECTIONS, MAX_CONNECTIONS_PER_ADDRESS);
    loop {
        let (sock, peer) = listener.accept().await?;
        sock.set_nodelay(true).ok();
        let Some(permit) = gate.try_acquire(peer.ip()) else { continue };
        let gw = gw.clone();
        tokio::spawn(async move {
            let _permit = permit;
            if let Err(e) = infinity_space_sim::gateway::connection(sock, gw).await {
                debug!(target: "infinity_server::gateway", "gateway connection {peer} ended: {e:#}");
            }
        });
    }
}

pub(crate) async fn chat(bind: String, hub: Arc<Hub>, write_timeout: Duration) -> Result<()> {
    let listener = TcpListener::bind(&bind).await?;
    info!(target: "infinity_server::chat", "chat (XMPP) listening on {bind}, domain {}", hub.host);
    let gate = Admission::new(MAX_CONNECTIONS, MAX_CONNECTIONS_PER_ADDRESS);
    loop {
        let (stream, peer) = listener.accept().await?;
        stream.set_nodelay(true).ok();
        let Ok(auth_deadline) = admission::deadline(Instant::now(), CHAT_AUTH_TIMEOUT_SECS) else { continue };
        let Some(permit) = gate.try_acquire(peer.ip()) else { continue };
        let hub = hub.clone();
        tokio::spawn(async move {
            let _permit = permit;
            if let Err(e) = infinity_space_sim::chat::connection(stream, hub, write_timeout, auth_deadline).await {
                debug!(target: "infinity_server::chat", "chat connection {peer} ended: {e:#}");
            }
        });
    }
}
