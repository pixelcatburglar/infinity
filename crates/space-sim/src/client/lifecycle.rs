//! Per-connection session ownership: one request child, one supervisor, and
//! the single ordinary cleanup they guarantee together.
//!
//! `Client::run` constructs the session synchronously: the caller's registry
//! guard, the online counter, the sender attachment, and one
//! `Arc<tokio::sync::Mutex<Session>>` shared by exactly two tasks. The request
//! child locks the session once and runs `Client::run_loop` to its end; the
//! supervisor joins it, becomes the session's only owner, and runs
//! `Client::finish` exactly once before the session's fields drop in
//! declaration order: client, online counter, sender, registration.
//!
//! Dropping `SessionRun` never aborts: it marks the registration
//! `CallerDropped`, the child exits at the existing cancellation points once
//! an in-flight request returns, and the detached supervisor still cleans up.
//! A caller that needs a task constructs `SessionRun` first and moves it in; a
//! request panic reaches the caller as the supervisor's join error after
//! cleanup ran. Committed work is not rolled back. A failed system actor marks
//! this exact session and waits for the same ordinary cleanup. No tables.
//! The same request child consumes narrow GM relocation and Conduit preparation
//! requests while idle. Conduit Ready retains that original Client until its
//! worker terminal; cancellation then follows the same ordinary cleanup.
//! Empty offers/withdrawals use only the atomic state. A submit publishes its
//! payload under the slot lock, which a pending withdrawal acquires before use.
//! Safe logoff exits the same request child with an actor-claimed ticket. The
//! supervisor still calls finish once: durable leave precedes activation and
//! transport flush/close. Timers never own a socket or spawn another cleanup.

use std::{future::Future, pin::Pin, sync::Arc, task::{Context, Poll}};

use anyhow::Result;
use tokio::task::JoinHandle;
use crate::client::Client;
use crate::db::Db;
use crate::live_sessions::{CallerGuard, Registration, SenderGuard};

/// A narrow idle-owner slot, not a second session owner or a request queue.
/// Withdrawing it drops a racing request before any other RPC awaits, so
/// overlapping transports cannot wait on each other's busy request loops.
#[derive(Default)]
pub(crate) struct TransportOwner {
    state: std::sync::atomic::AtomicU8,
    slot: std::sync::Mutex<Option<TransportRequest>>,
    pub(super) ready: tokio::sync::Notify,
}

impl TransportOwner {
    const OFFERED: u8 = 1;
    const PENDING: u8 = 2;

    pub(super) fn offer(&self) {
        self.state.store(Self::OFFERED, std::sync::atomic::Ordering::Release);
    }

    pub(super) fn withdraw(&self) -> Option<TransportRequest> {
        if self.state.swap(0, std::sync::atomic::Ordering::AcqRel) != Self::PENDING {
            return None;
        }
        infinity_core::poison::lock_or_exit(self.slot.lock()).take()
    }

    pub(crate) fn submit(&self, request: TransportRequest) -> bool {
        use std::sync::atomic::Ordering;
        if self.state.load(Ordering::Acquire) != Self::OFFERED { return false; }
        let mut slot = infinity_core::poison::lock_or_exit(self.slot.lock());
        // Publish while holding the slot: a racing withdrawal either wins the
        // CAS or waits for this exact request before entering other work.
        if self.state.compare_exchange(Self::OFFERED, Self::PENDING, Ordering::AcqRel, Ordering::Acquire).is_err() {
            return false;
        }
        *slot = Some(request);
        self.ready.notify_one();
        true
    }
}

pub(crate) enum TransportRequest {
    Relocate {
        expected: infinity_core::session::OnlineSession,
        destination: crate::services::ship::transport::Destination,
        reply: tokio::sync::oneshot::Sender<Result<(), infinity_service::call::CallError>>,
    },
    Conduit {
        expected: infinity_core::session::OnlineSession,
        ready: tokio::sync::oneshot::Sender<crate::space::NotifyTx>,
        terminal: tokio::sync::oneshot::Receiver<crate::services::ship::conduit::Arrival>,
    },
}

impl TransportRequest {
    pub(super) async fn consume(self, client: &mut Client, registration: &Registration) {
        let expected = match &self { Self::Relocate { expected, .. } | Self::Conduit { expected, .. } => expected };
        let valid = !registration.is_cancelled()
            && infinity_core::session::OnlineSession::from_session(&client.session).as_ref() == Some(expected);
        match self {
            Self::Relocate { destination, reply, .. } => {
                let result = if valid { crate::services::ship::transport::relocate(client, destination).await }
                    else { Err(infinity_service::call::notify_error(infinity_core::messages::gm::GM_TRANSPORT_CONFLICT)) };
                let _ = reply.send(result);
            }
            Self::Conduit { ready, terminal, .. } => {
                if !valid || ready.send(client.notify_tx.clone()).is_err() { return; }
                // Ready owns the original Client until the worker's terminal,
                // even when its socket or registration has since been cancelled.
                if let Ok(arrival) = client.wait_conduit(terminal).await {
                    arrival.apply(client);
                }
            }
        }
    }
}

/// Server online population counter delta when a session joins.
const ONLINE_JOIN_DELTA: i64 = 1;
/// Server online population counter delta when a session leaves.
const ONLINE_LEAVE_DELTA: i64 = -1;

/// The session both lifecycle tasks share; field order is its cleanup order.
struct Session {
    client: Client,
    _online: OnlineGuard,
    _sender: Option<SenderGuard>,
    registration: Registration,
}

/// One session's share of the online counter: `+1`/`-1`, each exactly once.
struct OnlineGuard {
    db: Db,
}

impl OnlineGuard {
    fn new(db: Db) -> Self {
        db.add_online(ONLINE_JOIN_DELTA);
        OnlineGuard { db }
    }
}

impl Drop for OnlineGuard {
    fn drop(&mut self) {
        self.db.add_online(ONLINE_LEAVE_DELTA);
    }
}

/// The owned future of one session. `caller` is declared before `supervisor`
/// so an unpolled drop still marks the registration `CallerDropped` first; the
/// supervisor handle then detaches and finishes cleanup on its own.
pub struct SessionRun {
    caller: CallerGuard,
    supervisor: JoinHandle<Result<()>>,
}

impl SessionRun {
    pub(super) fn new(mut client: Client, registration: Registration) -> Self {
        let caller = registration.caller_guard();
        client.failure = Some(registration.failure_target(&caller));
        let online = OnlineGuard::new(client.db.clone());
        let sender = registration.attach_sender(client.notify_tx.clone());
        registration.attach_transport(client.transport.clone());
        let session = Arc::new(tokio::sync::Mutex::new(Session { client, _online: online, _sender: sender, registration }));
        let child = tokio::spawn({
            let session = session.clone();
            // One async lock for the whole loop; a panic releases guard and
            // Arc but leaves `Client` for the supervisor.
            async move {
                let session = &mut *session.lock().await;
                session.client.run_loop(&mut session.registration).await
            }
        });
        let supervisor = tokio::spawn(async move {
            let result = match child.await {
                Ok(result) => result,
                Err(join) => Err(anyhow::Error::new(join)),
            };
            // Join consumed the child's Arc: this is the only owner left.
            let mut session = Arc::into_inner(session)
                .expect("session supervisor joins the only other owner")
                .into_inner();
            session.client.finish(&session.registration, result).await
        });
        SessionRun { caller, supervisor }
    }
}

impl Future for SessionRun {
    type Output = Result<()>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let this = self.get_mut();
        match Pin::new(&mut this.supervisor).poll(cx) {
            Poll::Pending => Poll::Pending,
            Poll::Ready(joined) => {
                this.caller.disarm();
                Poll::Ready(joined.unwrap_or_else(|join| Err(anyhow::Error::new(join))))
            }
        }
    }
}

#[cfg(all(test, feature = "tests-runtime"))]
mod tests;
