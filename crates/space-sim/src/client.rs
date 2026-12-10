//! One logged-in client's machoNet packet loop and ordered cleanup.
//! `Client::run` hands the session to the owned `lifecycle` boundary: a request
//! child runs the packet loop and a supervisor performs ordinary cleanup
//! exactly once, whether the loop ends normally, the caller is dropped, or a
//! request panics. Only a replacement emits the usurp close defined by
//! `carbon/common/script/net/machoNet.py`; a dropped caller is an ordinary
//! disconnect whose in-flight request finishes first. Session state uses the
//! game database and in-memory world; account ownership is process-local and
//! does not coordinate separate server processes.
//! A successful disconnect cleanup commits the selected character's logoff event.
//! Actor-timed transitions flush queued notifications and forward destiny batches while waiting.
//! `Client::leave_space` runs once per committed transition out of space: it severs the old
//! system's destiny channel and drops its unsent scene-bound packets while keeping other
//! notifications. A committed ship loss instead waits for the old system's actor and writes
//! the pending destruction batches to the transport before the session switch
//! (`Client::flush_destiny_actions`). Each destiny notification contains one logical stamp,
//! retaining action order within that stamp.
//! Initial state and incremental updates share an ordered channel; rebinding replaces it.
//! Outbox notifications and the following RPC response share one ordered write;
//! Destiny batches reuse inner pickle bytes while retaining receiver-owned flags.
//! Narrow skill-queue diagnostics observe selected RPCs and notification writes.
//! The internal pending-lock failure request keeps the failed attempt's
//! identity through dequeue; the `target` service wire stays unchanged.
//! An idle owner offers one GM relocation slot; starting any other work drops
//! that offer before awaiting, refusing forwarding instead of forming wait cycles.
//! Safe logoff is claimed by this request child from an actor-authorized
//! generation. Its existing supervisor leaves the world, then sends activation,
//! flushes and closes; ordinary abrupt disconnection still leaves immediately.

use infinity_wire::conn::{Conn, Writer};
use infinity_service::values::user_error;
use infinity_core::time::filetime_now;
use crate::db::Db;
use crate::handshake::Login;
use infinity_wire::macho::{cmd, Address, Packet, ERR_WRAPPEDEXCEPTION};
use crate::services::{self, presence}; use infinity_service::identity::Identity; use infinity_service::call::{Call, CallError};
use infinity_core::session::Session;
use infinity_config::Config;
use anyhow::{anyhow, Result};
use marshal::Value;
use std::sync::Arc;
use tokio::sync::mpsc;

use tracing::{debug, info, warn};

pub(crate) mod lifecycle;
mod skill_queue_diagnostics;
mod safe_logoff;

/// Internal pilot-channel request to recompile a brain.
pub(crate) const BRAIN_REFRESH: &str = "__brain";
/// Internal pilot-channel request to answer a discarded pending lock with the
/// client's `target` service `FailLockTarget`; never a broadcast name.
pub(crate) const TARGET_LOCK_FAILED: &str = "__target_lock_failed";
/// Identity of one discarded pending lock attempt. The internal request
/// carries it so a queued failure stays bound to the attempt that actually
/// failed; the client wire itself only carries the target.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct TargetLockFailure {
    pub(crate) character: i64,
    pub(crate) target: i64,
    pub(crate) attempt: u64,
}

impl TargetLockFailure {
    /// Decode the request's `[character, target, low, high]` payload; the two
    /// u32 words carry `attempt` losslessly, and any other shape is refused.
    fn from_args(args: &[Value]) -> Option<Self> {
        let [Value::Int(character), Value::Int(target), Value::Int(low), Value::Int(high)] = args else {
            return None;
        };
        let attempt = u64::from(u32::try_from(*low).ok()?) | (u64::from(u32::try_from(*high).ok()?) << u32::BITS);
        Some(Self { character: *character, target: *target, attempt })
    }
}

/// The internal pending-lock failure request the combat publisher sends to the
/// originating connection: `(channel name, [character, target, low, high])`.
pub(crate) fn target_lock_failure(character: i64, target: i64, attempt: u64) -> (String, Vec<Value>) {
    let [b0, b1, b2, b3, b4, b5, b6, b7] = attempt.to_le_bytes();
    (TARGET_LOCK_FAILED.into(), vec![
        Value::Int(character), Value::Int(target),
        Value::Int(i64::from(u32::from_le_bytes([b0, b1, b2, b3]))),
        Value::Int(i64::from(u32::from_le_bytes([b4, b5, b6, b7]))),
    ])
}

pub struct Client {
    pub conn: Writer,
    inbox: mpsc::UnboundedReceiver<Result<Option<Value>>>,
    pub world: Arc<crate::space::World>,
    /// Destiny events pushed by the solar system this client observes.
    pub destiny_tx: crate::space::DestinyTx,
    destiny_rx: mpsc::UnboundedReceiver<crate::space::SceneDelivery>,
    /// Notifications other tasks address to this client's character (crate::space::World::register_pilot).
    pub notify_tx: crate::space::NotifyTx,
    pub(crate) failure: Option<crate::live_sessions::FailureTarget>,
    transport: Arc<lifecycle::TransportOwner>,
    pub(crate) binding: Option<std::sync::Arc<crate::space::containment::PilotBinding>>,
    notify_rx: mpsc::UnboundedReceiver<(String, Vec<Value>)>,
    pub cfg: Arc<Config>,
    safe_logoff_completion: Option<crate::space::safe_logoff::Ticket>,
    pub db: Db,
    pub sde: Arc<infinity_sde::Sde>,
    pub chat: std::sync::Arc<crate::chat::Hub>,
    pub login: Login,
    pub session: Session,
    /// Packets queued by handlers for delivery at existing flush points.
    pub outbox: Vec<Packet>,
    /// Bound objects handed to this client: OID -> (service, bindParams).
    pub bound: std::collections::HashMap<String, (String, Value)>,
    /// Connection-local virtual skill state; never reserves or consumes items.
    pub(crate) rapid_licence_preview: Option<infinity_social::skills::rapid_licences::RapidLicencePreview>,
    /// One connection-local research cancellation prompt, bound to character and agent.
    pub(crate) research_cancel_confirmation: Option<(i64, i64)>,
    next_oid: i64,
}

impl crate::services::ship::observer::DockObserver for Client {
    fn accepted(&mut self, station: i64) {
        self.notify("OnDockingAccepted", vec![Value::Int(station)]);
    }

    async fn wait_pumping(&mut self, system: i64, delay_ms: u64) -> std::result::Result<bool, CallError> {
        Client::wait_pumping(self, system, delay_ms).await.map_err(CallError::Internal)
    }

    fn unobserve(&mut self) {
        self.leave_space();
    }
}

/// Abbreviated repr for logs.
pub fn short(v: &Value) -> String {
    let s = format!("{v:?}");
    if s.len() > 600 {
        format!("{}... ({} chars)", &s[..s.char_indices().take_while(|(i, _)| *i < 600).last().map(|(i, _)| i).unwrap_or(0)], s.len())
    } else {
        s
    }
}

impl Client {
    pub fn new(conn: Conn, cfg: Arc<Config>, db: Db, sde: Arc<infinity_sde::Sde>, chat: Arc<crate::chat::Hub>, world: Arc<crate::space::World>, login: Login) -> Self {
        let session = Session::new(login.session_id);
        let (conn, inbox) = conn.split();
        let (destiny_tx, destiny_rx) = mpsc::unbounded_channel();
        let (notify_tx, notify_rx) = mpsc::unbounded_channel();
        Client {
            conn,
            inbox,
            world,
            destiny_tx,
            destiny_rx,
            notify_tx,
            failure: None,
            transport: Default::default(),
            binding: None,
            notify_rx,
            safe_logoff_completion: None,
            cfg,
            db,
            sde,
            chat,
            login,
            session,
            outbox: Vec::new(),
            bound: Default::default(),
            rapid_licence_preview: None,
            research_cancel_confirmation: None,
            next_oid: 1,
        }
    }

    /// Register a bound object and return its wire form: `TY_CALLBACK(marshal((oid, refID)))`.
    pub fn bind(&mut self, service: &str, bind_params: Value) -> Value {
        let oid = format!("N={}:{}", self.cfg.server.node_id, self.next_oid);
        self.next_oid += 1;
        self.bound.insert(oid.clone(), (service.to_string(), bind_params));
        let reference = Value::tuple([Value::str(oid), Value::Int(filetime_now())]);
        Value::Callback(Box::new(Value::Bytes(marshal::dumps(&reference))))
    }

    fn proxy_address(&self) -> Address {
        Address::Node { node_id: self.cfg.server.node_id, service: None, call_id: Value::None }
    }

    /// Change session attributes and queue a SessionChangeNotification for the client.
    pub fn change_session(&mut self, updates: Vec<(&str, Value)>) {
        let old_identity = Identity::from_session(&self.session);
        let old = infinity_core::session::OnlineSession::from_session(&self.session);
        let change = self.session.apply(updates);
        if change.is_empty() {
            return;
        }
        if let Some(binding) = &self.binding {
            binding.abort_safe_logoff(crate::space::safe_logoff::Reason::Session);
        }
        let new = infinity_core::session::OnlineSession::from_session(&self.session);
        if old != new {
            let new_identity = Identity::from_session(&self.session);
            if let Some(previous) = &old {
                if new.as_ref().map(|s| s.character_id) != Some(previous.character_id) {
                    presence::offline_generation(&old_identity, &self.world, &self.chat, Some(previous.session_id));
                }
            }
            if let Some(current) = new {
                presence::online(&new_identity, &self.world, &self.chat, self.notify_tx.clone(), old.as_ref(), current);
            }
        }
        info!(target: "infinity_server::client", user = self.login.user_id, "session change {}", short(&marshal::Value::Dict(change.clone())));
        let packet = Packet::new(
            cmd::SESSIONCHANGENOTIFICATION,
            self.proxy_address(),
            Address::Client { client_id: self.login.client_id, call_id: Value::None, service: None },
            Value::Int(self.login.user_id),
            vec![Value::Int(self.session.sid), Value::tuple([Value::Int(0), Value::Dict(change)])],
        );
        self.outbox.push(packet);
    }

    /// Queue a broadcast notification (`sm.ScatterEvent(event, *args)` on the client).
    pub fn notify(&mut self, event: &str, args: Vec<Value>) {
        self.queue_notification(event, args);
    }

    /// The one receiver entry for the ballpark channel: a Destiny batch keeps
    /// the original stamp-grouped encoding, a scene-bound notification keeps
    /// its position in the channel's order. Only packets appended here are
    /// marked scene-bound so a ballpark reset drops exactly this stream.
    fn queue_scene_delivery(&mut self, delivery: crate::space::SceneDelivery, wait_for_bubble: bool) {
        let before = self.outbox.len();
        match delivery {
            crate::space::SceneDelivery::Destiny(batch) => {
                for payload in batch.payloads(wait_for_bubble) {
                    self.queue_notification_payload("DoDestinyUpdate", payload);
                }
            }
            crate::space::SceneDelivery::Notify { event, args } => self.queue_notification(event, args),
        }
        for packet in &mut self.outbox[before..] { packet.scene_bound = true; }
    }

    fn queue_notification(&mut self, event: &str, args: Vec<Value>) {
        let payload = Value::tuple([Value::Int(1), Value::Tuple(args)]);
        self.queue_notification_payload(event, Value::Bytes(marshal::dumps(&payload)));
    }

    fn queue_notification_payload(&mut self, event: &str, payload: Value) {
        let packet = Packet::new(
            cmd::NOTIFICATION,
            self.proxy_address(),
            Address::Broadcast { broadcast_id: Value::str(event), narrowcast: Value::list([]), idtype: Value::str("clientID") },
            Value::Int(self.login.user_id),
            vec![Value::tuple([Value::Int(0), payload])],
        );
        self.outbox.push(packet);
    }

    /// `target.FailLockTarget` as a service-destination notification: the body
    /// wraps `(1, method, (targetID,))`, which machoNet routes to the `target`
    /// service's method instead of a broadcast listener. The packet is built
    /// before the State check so no marshal or allocation work happens under
    /// the combat lock.
    fn queue_target_lock_failure(&mut self, args: &[Value]) {
        let Some(failure) = TargetLockFailure::from_args(args) else { return };
        if self.session.int("charid") != Some(failure.character) { return; }
        let payload = Value::tuple([Value::Int(1), Value::str("FailLockTarget"), Value::tuple([Value::Int(failure.target)])]);
        let packet = Packet::new(
            cmd::NOTIFICATION,
            self.proxy_address(),
            Address::Any { service: Some("target".into()), call_id: Value::None },
            Value::Int(self.login.user_id),
            vec![Value::tuple([Value::Int(0), Value::Bytes(marshal::dumps(&payload))])],
        );
        self.outbox.reserve(1);
        let outbox = &mut self.outbox;
        services::combat::targeting_charges::with_pending_failure_current(failure, move || outbox.push(packet));
    }

    async fn send(&mut self, p: &Packet) -> Result<()> {
        let result = self.conn.send(&p.to_value()).await;
        skill_queue_diagnostics::notification_write(self, p, result.is_ok());
        result
    }

    async fn flush(&mut self) -> Result<()> {
        self.flush_with_response(None).await
    }

    async fn flush_with_response(&mut self, response: Option<&Packet>) -> Result<()> {
        if self.outbox.is_empty() && response.is_none() { return Ok(()); }
        let packets = std::mem::take(&mut self.outbox);
        let result = async {
            for packet in packets.iter().chain(response) { self.conn.queue(&packet.to_value())?; }
            self.conn.flush().await
        }.await;
        for packet in &packets {
            skill_queue_diagnostics::notification_write(self, packet, result.is_ok());
        }
        result
    }

    /// Leave the currently observed solar system after a committed transition:
    /// unobserve, replace the destiny channel so the old system's sender can no
    /// longer reach this client, and drop queued but unsent DoDestinyUpdate
    /// packets from the old ballpark. Other notifications stay queued. Callers
    /// that stay in space re-observe with the new `destiny_tx`.
    pub(crate) fn leave_space(&mut self) {
        self.world.unobserve(self.login.client_id);
        self.reset_destiny();
    }

    /// Replace the ballpark stream and discard its unsent scene-bound packets.
    pub(crate) fn reset_destiny(&mut self) {
        let (destiny_tx, destiny_rx) = mpsc::unbounded_channel();
        self.destiny_tx = destiny_tx;
        self.destiny_rx = destiny_rx;
        self.outbox.retain(|packet| !packet.scene_bound);
    }

    /// Consume only the batches present at entry, preserving channel order.
    pub(crate) fn drain_destiny(&mut self) {
        for _ in 0..self.destiny_rx.len() {
            let Ok(delivery) = self.destiny_rx.try_recv() else { break };
            self.queue_scene_delivery(delivery, false);
        }
    }

    /// Wait until `system`'s actor has pushed every destiny action queued so far
    /// to this client's destiny channel, forward the pending batches as
    /// DoDestinyUpdate notifications through the usual path, then flush the
    /// outbox. A committed ship loss calls this before its session switch so the
    /// old ball's destruction reaches the transport first.
    pub(crate) async fn flush_destiny_actions(&mut self, system: i64) -> Result<()> {
        let (ack, receipt) = tokio::sync::oneshot::channel();
        self.world.with(system, move |s| s.queue_destiny_flush(ack)).await
            .ok_or_else(|| anyhow!("system actor stopped"))?;
        receipt.await.map_err(|_| anyhow!("destiny flush acknowledgement dropped"))?;
        self.drain_destiny();
        self.flush().await
    }

    /// Wait on the system actor while forwarding destiny updates and queued packets.
    /// Returns `Ok(false)` if the actor stops and `Err` if a transport flush fails.
    pub async fn wait_pumping(&mut self, system: i64, delay_ms: u64) -> Result<bool> {
        self.flush().await?;
        let world = self.world.clone();
        let timer = world.after(system, delay_ms);
        tokio::pin!(timer);
        loop {
            tokio::select! {
                result = &mut timer => return Ok(result),
                Some(events) = self.destiny_rx.recv() => {
                    self.queue_scene_delivery(events, false);
                    self.flush().await?;
                }
            }
        }
    }

    /// Once Ready, transport failure cannot release the original Client before
    /// its worker terminal; ordinary cleanup must observe the committed location.
    pub(crate) async fn wait_conduit<T>(&mut self, mut terminal: tokio::sync::oneshot::Receiver<T>)
        -> std::result::Result<T, tokio::sync::oneshot::error::RecvError> {
        let mut writable = self.flush().await.is_ok();
        loop {
            tokio::select! {
                result = &mut terminal => return result,
                Some(events) = self.destiny_rx.recv(), if writable => {
                    self.queue_scene_delivery(events, false);
                    writable = self.flush().await.is_ok();
                }
            }
        }
    }

    /// Hand this connection's session to its owned lifecycle: construction is
    /// synchronous and the returned `SessionRun` is the supervisor's future.
    pub fn run(self, registration: crate::live_sessions::Registration) -> lifecycle::SessionRun {
        lifecycle::SessionRun::new(self, registration)
    }

    /// The request child's whole packet loop, run once under the session lock.
    async fn run_loop(&mut self, registration: &mut crate::live_sessions::Registration) -> Result<()> {
        if registration.is_cancelled() {
            return Ok(());
        }
        let l = &self.login;
        let (uid, role, lang, addr) = (l.user_id, l.role, l.language_id.clone(), self.conn.peer.ip().to_string());
        self.change_session(vec![
            ("userid", Value::Int(uid)),
            ("role", Value::Int(role)),
            ("languageID", Value::str(lang)),
            ("address", Value::str(addr)),
            ("userType", Value::Int(20)),
        ]);
        self.flush().await?;

        let transport = self.transport.clone();
        loop {
            transport.offer();
            tokio::select! {
                biased;
                _ = registration.cancelled() => { drop(transport.withdraw()); break; }
                _ = transport.ready.notified() => {
                    if let Some(request) = transport.withdraw() { request.consume(self, registration).await; }
                }
                incoming = self.inbox.recv() => {
                    drop(transport.withdraw());
                    let Some(v) = incoming.transpose()?.flatten() else { break };
                    let packet = match Packet::from_value(&v) {
                        Ok(p) => p,
                        Err(e) => {
                            warn!(target: "infinity_server::client", "unparseable packet ({e}): {}", short(&v));
                            continue;
                        }
                    };
                    self.handle(packet).await?;
                }
                Some(events) = self.destiny_rx.recv() => {
                    drop(transport.withdraw());
                    self.queue_scene_delivery(events, false);
                }
                Some((event, args)) = self.notify_rx.recv() => {
                    drop(transport.withdraw());
                    if event == "__ship_destroyed" {
                        services::ship_destroyed(self, &args).await?;
                    } else if event == crate::space::safe_logoff::COMPLETE {
                        if self.accept_safe_logoff(registration, &args).await { break; }
                    } else if event == BRAIN_REFRESH {
                        if let Err(error) = services::dogma::brain::update(self).await {
                            match error {
                                CallError::Internal(error) => warn!(target: "infinity_server::client", "skill brain refresh failed: {error:#}"),
                                CallError::User { msg, .. } => warn!(target: "infinity_server::client", "skill brain refresh failed: {msg}"),
                            }
                        }
                    } else if event == services::chat::PERMISSIONS_REFRESH {
                        if let Some(room) = args.first().and_then(|value| value.as_text()) {
                            if let Err(error) = self.chat.refresh_permissions(&room).await {
                                warn!(target: "infinity_server::client", "chat permission refresh failed: {error:?}");
                            }
                        }
                    } else if event == "__session" {
                        // Another task changed this pilot's session (corporation membership): [(key, value)].
                        let pairs = infinity_core::session::decode_pairs(&args);
                        self.change_session(pairs.iter().map(|(k, v)| (k.as_str(), v.clone())).collect());
                    } else if event == TARGET_LOCK_FAILED {
                        crate::runtime_watchdog::watch("notification", "target_lock_failure", async {
                            self.queue_target_lock_failure(&args);
                        }).await;
                    } else {
                        self.notify(&event, args);
                    }
                }
            }
            if registration.is_cancelled() {
                break;
            }
            self.flush().await?;
        }
        Ok(())
    }

    /// The supervisor's one ordinary cleanup, after the request loop ended or
    /// its child panicked: usurp close only when a replacement took over, then
    /// leave and close exactly once, keeping the result's error priority.
    async fn finish(&mut self, registration: &crate::live_sessions::Registration, result: Result<()>) -> Result<()> {
        if registration.is_replaced() {
            if let Err(e) = self.conn.send(&infinity_wire::conn::usurped_close()).await {
                warn!(target: "infinity_server::client", user = self.login.user_id, "usurp close failed: {e:#}");
            }
        }
        let cleanup = self.leave_world().await;
        if let Err(e) = &cleanup {
            warn!(target: "infinity_server::client", user = self.login.user_id, "leave world failed: {e:#}");
        }
        let activation = if result.is_ok() && cleanup.is_ok() && !registration.is_cancelled()
            && self.safe_logoff_completion.take().is_some() {
            self.notify("OnSafeLogoffActivated", vec![]);
            self.flush().await
        } else { Ok(()) };
        let close = self.conn.close().await;
        if let Err(e) = &close {
            warn!(target: "infinity_server::client", user = self.login.user_id, "connection close failed: {e:#}");
        }
        info!(target: "infinity_server::client", user = self.login.user_id, "client disconnected");
        registration.record_cleanup(cleanup.is_ok(), close.is_ok());
        result.and(cleanup).and(activation).and(close)
    }

    /// The character leaves the game (disconnect, or logging off to character selection):
    /// out of its ballpark, and its ship out of space with its position remembered.
    pub async fn leave_world(&mut self) -> Result<()> {
        if let Some(char_id) = self.session.int("charid").filter(|id| *id != 0) {
            services::fleets::lifecycle::disconnect(&self.world, char_id, self.session.sid);
            self.change_session(vec![("fleetid", Value::None), ("wingid", Value::None), ("squadid", Value::None), ("fleetrole", Value::None)]);
        }
        let identity = Identity::from_session(&self.session);
        if let Some(binding) = &self.binding {
            binding.abort_safe_logoff(crate::space::safe_logoff::Reason::Manual);
        }
        let system = self.session.int("solarsystemid");
        let client_id = self.login.client_id;
        let world = std::sync::Arc::downgrade(&self.world);
        presence::leave(&identity, Some(self.login.user_id), &self.db, &self.world, &self.chat, &self.sde, system, Some(self.session.sid),
            move || { if let Some(world) = world.upgrade() { world.unobserve(client_id); } }).await
    }

    async fn handle(&mut self, p: Packet) -> Result<()> {
        #[cfg(all(test, feature = "tests-runtime"))]
        tests::panic_containment::inject(&p);
        match p.command {
            cmd::CALL_REQ => self.handle_call(p).await,
            cmd::PING_REQ => {
                let mut times = p.body.first().and_then(|t| t.items()).map(|t| t.to_vec()).unwrap_or_default();
                // The client's ping stats expect every hop of a proxy -> sol -> proxy round trip.
                let now = filetime_now();
                for hop in [
                    "proxy::handle_message",
                    "proxy::writing",
                    "server::handle_message",
                    "server::turnaround",
                    "server::writing",
                    "proxy::handle_message",
                    "proxy::writing",
                ] {
                    times.push(Value::tuple([Value::Int(now), Value::Int(now), Value::str(hop)]));
                }
                let rsp = p.response(cmd::PING_RSP, vec![Value::List(times)]);
                self.send(&rsp).await
            }
            cmd::NOTIFICATION => {
                let payload = p.body.first().map(unwrap_pickle).transpose()?;
                info!(target: "infinity_server::client", user = self.login.user_id, "client notification to {:?}: {}", p.destination.service(), payload.as_ref().map(short).unwrap_or_default());
                Ok(())
            }
            other => {
                warn!(target: "infinity_server::client", "unhandled packet command {other}: {:?}", p);
                Ok(())
            }
        }
    }

    async fn handle_call(&mut self, p: Packet) -> Result<()> {
        let mut key = (String::new(), String::new());
        let (result, timing) = crate::runtime_watchdog::measure(self.handle_call_inner(p, &mut key)).await;
        crate::runtime_watchdog::rpc(key, timing);
        result
    }

    async fn handle_call_inner(&mut self, p: Packet, key: &mut (String, String)) -> Result<()> {
        let outer = p.body.first().ok_or_else(|| anyhow!("CallReq without payload"))?;
        let parts = outer.items().ok_or_else(|| anyhow!("CallReq payload is not a tuple"))?;
        let is_object_call = parts.first().and_then(|v| v.as_int()) == Some(1);
        let inner = unwrap_pickle(outer)?;
        let tup = inner.items().ok_or_else(|| anyhow!("call tuple expected, got {inner:?}"))?;
        // Service call: (1, method, args, kwargs); object call: (oid, method, args, kwargs).
        let (target, method) = if is_object_call {
            (tup.first().and_then(|v| v.as_text()).map(|s| s.into_owned()).unwrap_or_default(), tup.get(1))
        } else {
            (p.destination.service().unwrap_or("").to_string(), tup.get(1))
        };
        let method = method.and_then(|m| m.as_text()).map(|m| m.into_owned()).unwrap_or_default();
        let args = tup.get(2).and_then(|a| a.items()).map(|a| a.to_vec()).unwrap_or_default();
        let mut kwargs = tup.get(3).cloned().unwrap_or(Value::Dict(vec![]));
        strip_macho_version(&mut kwargs);

        // Bound-object calls are addressed by OID; map back to (service, bindParams).
        let (service, bind_params) = if is_object_call {
            match self.bound.get(&target) {
                Some((svc, params)) => (svc.clone(), Some(params.clone())),
                None => (target.clone(), None),
            }
        } else {
            (target.clone(), None)
        };
        *key = (service, method);
        let (service, method) = (&key.0, &key.1);
        let request = match &p.source {
            Address::Client { call_id: Value::Int(call_id), .. }
            | Address::Node { call_id: Value::Int(call_id), .. }
            | Address::Any { call_id: Value::Int(call_id), .. } => {
                Some(infinity_service::call::RequestKey { session_id: self.session.sid, call_id: *call_id })
            }
            _ => None,
        };
        let call = Call { request,
            service: &service,
            method: &method,
            args: &args,
            kwargs: &kwargs,
            bound: is_object_call,
            bind_params: bind_params.as_ref(),
        };
        let mut diagnostic = skill_queue_diagnostics::begin(self, &p, &call);
        // The client asks these on every inventory listing (several a second in space).
        const UNLOGGED: [&str; 2] = ["ListSoulBound", "ListServiceLifeDamage"];
        if diagnostic.is_none() && !UNLOGGED.contains(&method.as_str()) {
            debug!(target: "infinity_server::client",
                user = self.login.user_id,
                "call {}{service}::{method}{}",
                if is_object_call { "bound " } else { "" },
                short(&marshal::Value::Tuple(args.clone()))
            );
        }
        let result = services::dispatch(self, &call).await;
        if let Some(diagnostic) = diagnostic.as_mut() {
            diagnostic.observe_result(&result);
        }
        // Session changes caused by the call reach the client before its response.
        // A retiring system is the one exception: the connection ends before the
        // queued messages of that call are flushed or answered.
        let rsp = match result {
            Ok(ret) => p.response(cmd::CALL_RSP, vec![Value::Bytes(marshal::dumps(&ret))]),
            Err(CallError::User { msg, dict }) => {
                info!(target: "infinity_server::client", user = self.login.user_id, "{target}::{method} -> UserError {msg}");
                let exc = user_error(&msg, dict);
                p.error_response(ERR_WRAPPEDEXCEPTION, Value::tuple([Value::Bytes(marshal::dumps(&exc))]))
            }
            Err(CallError::Internal(e)) => {
                if e.downcast_ref::<crate::space::containment::ActorRetiring>().is_some() {
                    if let Some(diagnostic) = diagnostic {
                        diagnostic.finish(None, skill_queue_diagnostics::RpcWrite::NotAttempted);
                    }
                    return Err(e);
                }
                warn!(target: "infinity_server::client", user = self.login.user_id, "{target}::{method} failed: {e:#}");
                let exc = Value::Reduce {
                    data: Box::new(Value::tuple([Value::global("exceptions.RuntimeError"), Value::tuple([Value::str(format!("{e:#}"))])])),
                    list: vec![],
                    dict: vec![],
                };
                p.error_response(ERR_WRAPPEDEXCEPTION, Value::tuple([Value::Bytes(marshal::dumps(&exc))]))
            }
        };
        let result = self.flush_with_response(Some(&rsp)).await;
        if let Some(diagnostic) = diagnostic {
            let write = if result.is_ok() {
                skill_queue_diagnostics::RpcWrite::Ok
            } else {
                skill_queue_diagnostics::RpcWrite::Failed
            };
            diagnostic.finish(Some(&rsp), write);
        }
        result
    }
}

/// Remove the transport-only protocol kwarg before service dispatch.
fn strip_macho_version(kwargs: &mut Value) {
    if let Value::Dict(entries) = kwargs {
        entries.retain(|(key, _)| key.as_text().as_deref() != Some("machoVersion"));
    }
}

/// `(flag, pickle)` -> the unmarshalled pickle.
fn unwrap_pickle(outer: &Value) -> Result<Value> {
    let pickle = outer.items().and_then(|t| t.get(1)).ok_or_else(|| anyhow!("expected (flag, pickle), got {outer:?}"))?;
    let bytes = pickle.as_bytes().ok_or_else(|| anyhow!("pickle is not a string: {pickle:?}"))?;
    Ok(marshal::loads(bytes)?)
}



#[cfg(all(test, feature = "tests-runtime"))] pub(crate) mod tests;
