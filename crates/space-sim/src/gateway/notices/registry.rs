//! Generation-guarded ephemeral application stream registry.
//! Mirrors noticeConsumer.py target validation. Public equipped-title queries
//! establish application-scoped interests; corporation notices may retain earned
//! holders alongside current members. Nondirect deliveries use application targets.
//! Interests and publication gates remain transient, not durable subscriptions.
use std::{collections::{HashMap, HashSet}, sync::{Arc, Mutex, Weak}};
use bytes::Bytes;
use tokio::sync::{mpsc, oneshot};
use infinity_core::session::OnlineSession;
use {crate::gateway::notices::GatewayNotice, infinity_wire::protocol::target_group::Target};

type Application = [u8; 16];
#[derive(Clone, Copy, PartialEq, Eq)]
struct Binding { user: i64, character: i64, session: i64 }
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Publication { Corporation(i64), Title(i64) }
#[derive(Clone)]
pub(crate) struct NoticeHub(Arc<Mutex<State>>);
struct State { next: u64, applications: HashMap<Application, Entry>, publications: HashMap<Publication, Weak<tokio::sync::Mutex<()>>> }
struct Entry { epoch: u64, leases: usize, binding: Option<Binding>, writer: Option<Writer>, title_queries: HashSet<i64> }
struct Writer { generation: u64, tx: mpsc::Sender<Bytes>, cancel: oneshot::Sender<()> }
pub(crate) struct Lease { hub: NoticeHub, application: Application, epoch: u64 }
pub(crate) struct Registration { lease: Lease, generation: u64, pub(crate) rx: mpsc::Receiver<Bytes>, pub(crate) cancelled: oneshot::Receiver<()> }
impl Default for NoticeHub { fn default() -> Self { Self::new() } }
impl NoticeHub {
    pub(crate) fn new() -> Self { Self(Arc::new(Mutex::new(State { next: 0, applications: HashMap::new(), publications: HashMap::new() }))) }
    pub(in crate::gateway) fn lease(&self, application: Application) -> Lease {
        let mut state = infinity_core::poison::lock_or_exit(self.0.lock());
        if !state.applications.contains_key(&application) {
            state.next = state.next.wrapping_add(1);
            let epoch = state.next;
            state.applications.insert(application, Entry { epoch, leases: 0, binding: None, writer: None, title_queries: HashSet::new() });
        }
        let entry = state.applications.get_mut(&application).unwrap();
        entry.leases += 1;
        Lease { hub: self.clone(), application, epoch: entry.epoch }
    }
    pub(crate) fn register(&self, application: Application, capacity: usize) -> Registration {
        let (tx, rx) = mpsc::channel(capacity);
        let (cancel, cancelled) = oneshot::channel();
        let mut state = infinity_core::poison::lock_or_exit(self.0.lock());
        state.next = state.next.wrapping_add(1);
        let generation = state.next;
        if !state.applications.contains_key(&application) {
            state.applications.insert(application, Entry { epoch: generation, leases: 0, binding: None, writer: None, title_queries: HashSet::new() });
        }
        let entry = state.applications.get_mut(&application).unwrap();
        entry.leases += 1;
        if let Some(old) = entry.writer.take() { let _ = old.cancel.send(()); }
        entry.writer = Some(Writer { generation, tx, cancel });
        Registration { lease: Lease { hub: self.clone(), application, epoch: entry.epoch }, generation, rx, cancelled }
    }
    /// Public equipped-title queries establish interest for this live application.
    /// Interests disappear with its stream/request leases; no global broadcast.
    pub(crate) fn watch_title(&self, application: Application, character: i64) {
        let mut state = infinity_core::poison::lock_or_exit(self.0.lock());
        if let Some(entry) = state.applications.get_mut(&application) { entry.title_queries.insert(character); }
    }
    pub(crate) fn dispatch(&self, notice: GatewayNotice, resolver: impl Fn(i64) -> Option<OnlineSession>) {
        let mut frame: Option<Bytes> = None;
        let candidates: Vec<_> = {
            let state = infinity_core::poison::lock_or_exit(self.0.lock());
            state.applications.iter().filter_map(|(&application, entry)| entry.writer.as_ref().map(|writer| (application, entry.epoch, entry.binding, writer.generation, writer.tx.clone(), notice.title_subject.is_some_and(|character| entry.title_queries.contains(&character))))).collect()
        };
        for (application, epoch, binding, generation, tx, title_interest) in candidates {
            let current = binding.and_then(|b| resolver(b.character).filter(|s| s.character_id == b.character && s.user_id == Some(b.user) && s.session_id == b.session));
            if binding.is_some() && current.is_none() {
                let mut state = infinity_core::poison::lock_or_exit(self.0.lock());
                if let Some(entry) = state.applications.get_mut(&application) {
                    if entry.epoch == epoch && entry.binding == binding { entry.binding = None; }
                }
            }
            if !notice.delivers_to(&application, current.as_ref()) { continue; }
            let direct = matches_target(&notice.target, current.as_ref(), &application);
            let retained = matches!(&notice.target, Target::Corporation(_))
                && current.as_ref().is_some_and(|session| notice.retained_characters.as_ref()
                    .is_some_and(|characters| characters.binary_search(&session.character_id).is_ok()));
            if !title_interest && !direct && !retained { continue; }
            // The client validates the envelope target against its own session.
            // An observer or departed earned-right holder must receive an
            // application target instead of another character/corporation target.
            let outgoing = if !direct {
                match notice.retarget(Target::ApplicationInstanceUuid(application.to_vec())) {
                    Ok(notice) => notice.frame(),
                    Err(error) => {
                        tracing::warn!(target: "infinity_server::gateway::notices", ?error, "supplemental notice target construction failed");
                        continue;
                    }
                }
            } else { frame.get_or_insert_with(|| notice.frame()).clone() };
            if tx.try_send(outgoing).is_err() { self.remove_writer(application, epoch, generation); }
        }
    }
    fn remove_writer(&self, application: Application, epoch: u64, generation: u64) {
        let mut state = infinity_core::poison::lock_or_exit(self.0.lock());
        if let Some(entry) = state.applications.get_mut(&application) {
            if entry.epoch == epoch && entry.writer.as_ref().is_some_and(|w| w.generation == generation) {
                if let Some(writer) = entry.writer.take() { let _ = writer.cancel.send(()); }
            }
        }
    }

    /// The corporation's publication gate, held across its write and the
    /// post-commit dispatch. A later write for the same corporation waits; other
    /// corporations do not. Dead entries are dropped on the next acquire.
    pub(crate) async fn corporation_publication(&self, corporation: i64) -> tokio::sync::OwnedMutexGuard<()> {
        self.publication(Publication::Corporation(corporation)).await
    }
    pub(crate) async fn title_publication(&self, character: i64) -> tokio::sync::OwnedMutexGuard<()> {
        self.publication(Publication::Title(character)).await
    }
    async fn publication(&self, subject: Publication) -> tokio::sync::OwnedMutexGuard<()> {
        let gate = {
            let mut state = infinity_core::poison::lock_or_exit(self.0.lock());
            state.publications.retain(|_, weak| weak.strong_count() != 0);
            match state.publications.get(&subject).and_then(Weak::upgrade) {
                Some(gate) => gate,
                None => {
                    let gate = Arc::new(tokio::sync::Mutex::new(()));
                    state.publications.insert(subject, Arc::downgrade(&gate));
                    gate
                }
            }
        };
        gate.lock_owned().await
    }

    /// Corporations that still have a publication gate. The next acquire drops
    /// entries whose guard is gone; this read does not.
    #[cfg(all(test, feature = "tests-gateway"))]
    pub(super) fn publication_corporations(&self) -> Vec<i64> {
        let state = infinity_core::poison::lock_or_exit(self.0.lock());
        let mut ids: Vec<i64> = state.publications.keys().filter_map(|subject| match subject { Publication::Corporation(id) => Some(*id), Publication::Title(_) => None }).collect();
        ids.sort_unstable();
        ids
    }
}
impl Lease {
    pub(in crate::gateway) fn bind(&self, session: &OnlineSession, resolver: impl Fn(i64) -> Option<OnlineSession>) {
        let Some(user) = session.user_id else { return };
        let binding = Binding { user, character: session.character_id, session: session.session_id };
        let previous = {
            let state = infinity_core::poison::lock_or_exit(self.hub.0.lock());
            let Some(entry) = state.applications.get(&self.application).filter(|entry| entry.epoch == self.epoch) else { return };
            entry.binding
        };
        let is_current = |b: Binding| resolver(b.character).is_some_and(|s| s.character_id == b.character && s.user_id == Some(b.user) && s.session_id == b.session);
        if !is_current(binding) || previous.is_some_and(|old| old != binding && is_current(old)) { return; }
        let mut state = infinity_core::poison::lock_or_exit(self.hub.0.lock());
        if let Some(entry) = state.applications.get_mut(&self.application) {
            if entry.epoch == self.epoch && entry.binding == previous { entry.binding = Some(binding); }
        }
    }
}
impl Drop for Lease {
    fn drop(&mut self) {
        let mut state = infinity_core::poison::lock_or_exit(self.hub.0.lock());
        if let Some(entry) = state.applications.get_mut(&self.application) {
            if entry.epoch == self.epoch {
                entry.leases -= 1;
                if entry.leases == 0 { state.applications.remove(&self.application); }
            }
        }
    }
}
impl Drop for Registration {
    fn drop(&mut self) { self.lease.hub.remove_writer(self.lease.application, self.lease.epoch, self.generation); }
}
fn matches_target(target: &Target, session: Option<&OnlineSession>, application: &Application) -> bool {
    match target {
        Target::ApplicationInstanceUuid(id) => id.as_slice() == application,
        Target::SolarSystem(id) => session.and_then(|s| s.system_id) == Some(i64::from(*id)),
        Target::User(id) => session.and_then(|s| s.user_id) == Some(i64::from(*id)),
        Target::Character(id) => session.is_some_and(|s| s.character_id == i64::from(*id)),
        Target::Corporation(id) => session.and_then(|s| s.corporation_id) == Some(i64::from(*id)),
        Target::Alliance(id) => session.and_then(|s| s.alliance_id) == Some(i64::from(*id)),
    }
}
