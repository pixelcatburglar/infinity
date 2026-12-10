//! Ordered post-commit service effects and client notifications.
//! Notifications correspond to client scatter events; durable game events are
//! prepared in the source transaction and published after commit.
//! Application-specific effects are dispatched by their owning service, including
//! typed gateway and sovereignty publications.
//! Direct client notifications can also be delivered through a supplied sender.

use std::{convert::Infallible, fmt::Display};
use marshal::Value;
use crate::{client::Client, lua::events::GameEvent, progress::{AfterCommit, Prepare, PrepareCx, PrepareError, Registry}, space::{NotifyTx, World}}; use infinity_service::call::CallError;

/// Server design: events without producer-specific metadata have an empty context.
const DEFAULT_CONTEXT: &str = "{}";
/// Server design: default origin for events emitted by this server.
const DEFAULT_ORIGIN: &str = "server";

pub struct Outbox<E = Infallible> {
    entries: Vec<Entry<E>>,
    /// Commit latches of rare law mutations performed in this attempt. The
    /// synchronous `AfterCommit` marks them after COMMIT released the row
    /// locks and before post-commit dispatch, so a dispatch error cannot make
    /// a committed attempt look unproved.
    attempts: Vec<std::sync::Arc<crate::space::combat::law::LawAttempt>>,
    crime: Vec<std::sync::Arc<std::sync::Mutex<Option<crate::services::crimewatch::law::CrimeCommit>>>>,
    cargo: Vec<std::sync::Arc<std::sync::atomic::AtomicBool>>,
}

impl<E> Default for Outbox<E> {
    fn default() -> Self { Self { entries: Vec::new(), attempts: Vec::new(), crime: Vec::new(), cargo: Vec::new() } }
}

/// Stable identity of a committed business fact, scoped by its event kind.
pub(crate) struct SourceKey {
    key: String,
    ordinal: Option<i64>,
}
impl SourceKey {
    pub(crate) fn new(kind: &'static str, id: i64) -> Self {
        Self { key: format!("{kind}:{id}"), ordinal: None }
    }
    pub(crate) fn canonical(kind: &'static str, identity: impl Display, ordinal: i64) -> Self {
        Self { key: format!("{kind}:{identity}"), ordinal: Some(ordinal) }
    }
    pub(crate) fn as_str(&self) -> &str { &self.key }
}

enum Entry<E> {
    Notification(Notification),
    Operation(E),
    Event { event: GameEvent, occurred_at: i64, source_key: Option<String>, source_ordinal: Option<i64> },
    /// A crime receipt already inserted by the same transaction's claim.
    /// Prepare must not stage it again; AfterCommit publishes it as the
    /// ordinary committed event.
    ClaimedEvent { event: GameEvent },
}
pub(crate) enum Effect<E> {
    Notification(Notification),
    Operation(E),
}

pub(crate) enum Notification {
    DirectClient { event: String, args: Vec<Value> },
    Pilot { char_id: i64, event: String, args: Vec<Value> },
    Sender { sender: NotifyTx, event: String, args: Vec<Value> },
    Gateway(crate::gateway::notices::GatewayNotice),
    Sovereignty(crate::services::sovereignty::CommittedPublication),
    ShipCosmetics(crate::space::ship_cosmetics::CommittedSkin),
    SovUpgrades(crate::services::sov_upgrades::model::UpgradeEffectsSnapshot),
    PersistentDebris { world: std::sync::Arc<World>, system:i64, root:i64 },
    MercenaryDen(infinity_storage::dao::mercenary_dens::Row,std::sync::Arc<crate::lua::content::mercenary_dens::Policy>),
}

impl<E> Outbox<E> {
    pub fn notify_client(&mut self, event: &str, args: Vec<Value>) {
        self.entries.push(Entry::Notification(Notification::DirectClient { event: event.into(), args }));
    }
    pub fn notify_pilot(&mut self, char_id: i64, event: &str, args: Vec<Value>) {
        self.entries.push(Entry::Notification(Notification::Pilot { char_id, event: event.into(), args }));
    }
    pub fn notify_sender(&mut self, sender: NotifyTx, event: &str, args: Vec<Value>) {
        self.entries.push(Entry::Notification(Notification::Sender { sender, event: event.into(), args }));
    }
    pub(crate) fn notify_gateway(&mut self, notice: crate::gateway::notices::GatewayNotice) {
        self.entries.push(Entry::Notification(Notification::Gateway(notice)));
    }
    pub(crate) fn ship_cosmetics(&mut self, change: crate::space::ship_cosmetics::CommittedSkin) {
        self.entries.push(Entry::Notification(Notification::ShipCosmetics(change)));
    }
    pub(crate) fn sovereignty(&mut self, publication: crate::services::sovereignty::CommittedPublication) { self.entries.push(Entry::Notification(Notification::Sovereignty(publication))); }
    pub(crate) fn sov_upgrades(&mut self, snapshot: crate::services::sov_upgrades::model::UpgradeEffectsSnapshot) {
        self.entries.push(Entry::Notification(Notification::SovUpgrades(snapshot)));
    }
    pub(crate) fn persistent_debris(&mut self, world:std::sync::Arc<World>,system:i64,root:i64) {
        self.entries.push(Entry::Notification(Notification::PersistentDebris{world,system,root}));
    }
    pub(crate) fn mercenary_den(&mut self,row:infinity_storage::dao::mercenary_dens::Row,policy:std::sync::Arc<crate::lua::content::mercenary_dens::Policy>) {
        self.entries.push(Entry::Notification(Notification::MercenaryDen(row,policy)));
    }
    pub fn event(&mut self, event: GameEvent) {
        self.entries.push(Entry::Event { event, occurred_at: infinity_core::time::filetime_now(), source_key: None, source_ordinal: None });
    }
    pub(crate) fn event_from(&mut self, source: SourceKey, event: GameEvent) {
        self.entries.push(Entry::Event {
            event, occurred_at: infinity_core::time::filetime_now(),
            source_key: Some(source.key), source_ordinal: source.ordinal,
        });
    }
    /// Record a receipt this transaction already claimed. AfterCommit publishes
    /// that event; prepare does not stage it again.
    pub(crate) fn claimed_event(&mut self, event: GameEvent) {
        self.entries.push(Entry::ClaimedEvent { event });
    }
    pub fn operation(&mut self, operation: E) { self.entries.push(Entry::Operation(operation)); }
    /// Register the commit latch of a rare law mutation performed by this
    /// attempt. The synchronous `AfterCommit` marks it only after COMMIT.
    pub(crate) fn law_attempt(&mut self, attempt: std::sync::Arc<crate::space::combat::law::LawAttempt>) {
        if !self.attempts.iter().any(|registered| std::sync::Arc::ptr_eq(registered, &attempt)) {
            self.attempts.push(attempt);
        }
    }
    pub(crate) fn crime_commit(&mut self, commit: std::sync::Arc<std::sync::Mutex<Option<crate::services::crimewatch::law::CrimeCommit>>>) { self.crime.push(commit); }
    pub(crate) fn cargo_commit(&mut self, committed: std::sync::Arc<std::sync::atomic::AtomicBool>) { self.cargo.push(committed); }
    /// Append a child outbox, retargeting its notifications without discarding
    /// operations or durable events.
    pub(crate) fn append_routed(&mut self, child: Self, mut route: impl FnMut(Notification) -> Notification) {
        for attempt in child.attempts { self.law_attempt(attempt); }
        self.crime.extend(child.crime);
        self.cargo.extend(child.cargo);
        self.entries.extend(child.entries.into_iter().map(|entry| match entry {
            Entry::Notification(notification) => Entry::Notification(route(notification)),
            entry => entry,
        }));
    }
    pub(crate) fn into_entries(self) -> Vec<Effect<E>> {
        self.entries.into_iter().map(|entry| match entry {
            Entry::Notification(n) => Effect::Notification(n),
            Entry::Operation(o) => Effect::Operation(o),
            Entry::Event { .. } | Entry::ClaimedEvent { .. } => panic!("unprepared event reached custom dispatcher"),
        }).collect()
    }
}
impl<E: Send> infinity_service::outbox::Notifications for Outbox<E> {
    fn notify_client(&mut self, event: &str, args: Vec<Value>) {
        Outbox::notify_client(self, event, args);
    }
    fn notify_pilot(&mut self, character: i64, event: &str, args: Vec<Value>) {
        Outbox::notify_pilot(self, character, event, args);
    }
}

impl<E: Send> infinity_service::outbox::AccountNotifications for Outbox<E> {
    fn notify_account(&mut self, user: i64, notices: impl IntoIterator<Item = (&'static str, Vec<Value>)>) {
        if let Some(sender) = crate::live_sessions::sender(user) {
            let mut notices = notices.into_iter().peekable();
            while let Some((event, args)) = notices.next() {
                if notices.peek().is_none() {
                    self.notify_sender(sender, event, args);
                    break;
                }
                self.notify_sender(sender.clone(), event, args);
            }
        }
    }
}

impl<E: Send> infinity_service::outbox::OperationSink<E> for Outbox<E> {
    fn operation(&mut self, operation: E) { Outbox::operation(self, operation); }
}

impl<E: Send> infinity_economy::wallets::WalletEvents for Outbox<E> {
    fn wallet_changed(&mut self, owner_id: i64, account_key: i32, balance: infinity_core::isk::IskAmount, delta: infinity_core::isk::IskAmount) {
        self.event(GameEvent::WalletChanged { owner_id, account_key, balance, delta });
    }
}

impl<E: Send> infinity_economy::plex_vault::PlexNotices for Outbox<E> {
    fn plex_balance_changed(&mut self, user_id: i64, transaction_id: i64, created: i64, delta: i128, balance_after: i128) -> Result<(), CallError> {
        let notice = crate::gateway::plex::balance_changed_notice(user_id, transaction_id, created, delta, balance_after)
            .map_err(crate::gateway::notices::producer_error)?;
        self.notify_gateway(notice);
        Ok(())
    }
}


fn subject(event: &GameEvent) -> Option<i64> {
    match event {
        GameEvent::CharacterSelected { char_id, .. } | GameEvent::CharacterLoggedOff { char_id, .. }
        | GameEvent::Undocked { char_id, .. } | GameEvent::Docked { char_id, .. }
        | GameEvent::Jumped { char_id, .. } | GameEvent::ShipLost { char_id, .. }
        | GameEvent::NpcKilled { char_id, .. } | GameEvent::ItemsMoved { char_id, .. }
        | GameEvent::SkillTrained { char_id, .. } | GameEvent::SkillStateChanged { char_id }
        | GameEvent::MarketOrderPlaced { char_id, .. }
        | GameEvent::MissionAccepted { char_id, .. } | GameEvent::MissionCompleted { char_id, .. }
        | GameEvent::BallparkBound { char_id, .. } | GameEvent::Targeted { char_id, .. }
        | GameEvent::Damaged { char_id, .. } | GameEvent::ModuleCycleEnded { char_id, .. }
        | GameEvent::WarpArrived { char_id, .. } | GameEvent::OreMined { char_id, .. }
        | GameEvent::GasHarvested { char_id, .. } | GameEvent::ManufacturingInstalled { char_id, .. }
        | GameEvent::ManufacturingDelivered { char_id, .. } | GameEvent::SignatureResolved { char_id, .. }
        | GameEvent::WreckSalvaged { char_id, .. } | GameEvent::ContainerHacked { char_id, .. }
        | GameEvent::LoyaltyPointsEarned { char_id, .. } | GameEvent::DailyGoalCompleted { char_id, .. }
        | GameEvent::AbyssalRunCompleted { char_id, .. }
        | GameEvent::EverMarksEarned { char_id, .. } => Some(*char_id),
        GameEvent::WarpCompleted { .. } | GameEvent::ModuleFitted { .. }
        | GameEvent::ChargesLoaded { .. } | GameEvent::ShipBoarded { .. }
        | GameEvent::AgentConversationStarted { .. } | GameEvent::AgentMissionRequested { .. }
        | GameEvent::ConversationInvited { .. } | GameEvent::SkillTrainingStarted { .. }
        | GameEvent::SkillInjected { .. } | GameEvent::CorporationJoined { .. }
        | GameEvent::MailSent { .. } | GameEvent::ContactAdded { .. }
        | GameEvent::ItemsReprocessed { .. } | GameEvent::StargateJumped { .. }
        | GameEvent::WormholeEntered { .. } | GameEvent::DistributionSiteEntered { .. }
        | GameEvent::MiningCyclesCompleted { .. } | GameEvent::MiningLaserActivated { .. } => crate::lua::events::operations::subject(event),
        GameEvent::IndustryJobCompleted { .. } | GameEvent::EpicArcCompleted { .. }
        | GameEvent::ExplorationSiteEntered { .. } => crate::lua::events::operations::subject(event),
        GameEvent::ExplorationSiteCompleted { .. } => None,
        GameEvent::DuelAccepted { challenger_id, .. } => Some(*challenger_id),
        GameEvent::WalletChanged { .. } | GameEvent::MarketOrderFilled { .. } => None,
        GameEvent::CombatActionsApplied { .. } | GameEvent::DamageApplied { .. } | GameEvent::RemoteRepairApplied { .. }
        | GameEvent::WarpScrambleApplied { .. } | GameEvent::NpcDestroyed { .. }
        | GameEvent::LossSettled { .. } | GameEvent::PlayerKillCredited { .. }
        | GameEvent::CrimeAccepted { .. } => crate::lua::events::combat::subject(event),
    }
}

impl<E: Prepare> Prepare for Outbox<E> {
    fn prepare<'a, 'tx>(&'a mut self, tx: &'a crate::db::Transaction<'tx>, context: &'a mut PrepareCx) -> infinity_storage::transaction::TxFuture<'a, (), PrepareError> {
        Box::pin(async move {
            for entry in &mut self.entries {
                match entry {
                    Entry::Operation(operation) => operation.prepare(tx, context).await?,
                    Entry::Notification(_) => {},
                    Entry::Event { event, occurred_at, source_key, source_ordinal } => {
                        if matches!(event, GameEvent::Targeted { .. } | GameEvent::Damaged { .. } | GameEvent::ModuleCycleEnded { .. } | GameEvent::WarpArrived { .. }) {
                            return Err(PrepareError::Progress(anyhow::anyhow!("live-only event in durable outbox")));
                        }
                        if (crate::lua::events::combat::kind(event).is_some() || crate::lua::events::goals::kind(event).is_some()) && (source_key.is_none() || source_ordinal.is_none()) {
                            return Err(PrepareError::Progress(anyhow::anyhow!("canonical event requires a source and ordinal")));
                        }
                        let (invocation, current) = context.next_source()?;
                        let (namespace, key) = match source_key.take() {
                            Some(key) => ("business".to_owned(), key),
                            None => (invocation, current.to_string()),
                        };
                        *source_key = Some(key.clone());
                        let (event_time, fact_context, origin) = match event.resource_metadata().or_else(|| crate::lua::events::combat::metadata(event)).or_else(|| crate::lua::events::goals::metadata(event)).or_else(|| crate::lua::events::movement::metadata(event)).or_else(|| crate::lua::events::achievements::metadata(event)) {
                            Some((time, fact)) => (time, serde_json::to_string(fact).map_err(|e| PrepareError::Progress(e.into()))?, fact.origin.as_str()),
                            None => (crate::lua::events::operations::occurred_at(event).unwrap_or(*occurred_at), DEFAULT_CONTEXT.to_owned(), DEFAULT_ORIGIN),
                        };
                        context.stage(crate::dao::progress::JournalEvent {
                            source_namespace: namespace, source_key: key, schema_version: crate::progress::codec::SCHEMA_VERSION,
                            kind: event.kind().to_owned(), occurred_at: event_time, recorded_at: infinity_core::time::filetime_now(),
                            payload: crate::progress::codec::encode(event).map_err(PrepareError::Progress)?, context: fact_context,
                            origin: origin.into(), ordinal: match source_ordinal { Some(ordinal) => *ordinal, None => i64::try_from(current).map_err(|e| PrepareError::Progress(e.into()))? },
                            subject_character_id: subject(event),
                        });
                    }
                    Entry::ClaimedEvent { .. } => {}
                }
            }
            Ok(())
        })
    }
}
impl<E: AfterCommit> AfterCommit for Outbox<E> {
    fn after_commit(&mut self, registry: &Registry, committed: &std::collections::HashSet<String>) -> crate::progress::AfterCommitHandle {
        for attempt in self.attempts.drain(..) { attempt.mark_committed(); }
        for committed in self.cargo.drain(..) { committed.store(true, std::sync::atomic::Ordering::Release); }
        for commit in self.crime.drain(..) { if let Some(commit) = infinity_core::poison::lock_or_exit(commit.lock()).take() { commit.publish(); } }
        let mut actions = Vec::new();
        self.entries.retain_mut(|entry| match entry {
            Entry::Operation(operation) => {
                actions.push(crate::progress::AfterCommitAction::Child(operation.after_commit(registry, committed)));
                true
            }
            Entry::Notification(_) => true,
            Entry::Event { event, source_key, .. } => {
                let key = source_key.as_ref().expect("committed progress event was not prepared");
                if committed.contains(key) { actions.push(crate::progress::AfterCommitAction::Event(event.clone())); }
                false
            }
            Entry::ClaimedEvent { event, .. } => {
                actions.push(crate::progress::AfterCommitAction::Event(event.clone()));
                false
            }
        });
        crate::progress::AfterCommitHandle::new(registry.clone(), actions)
    }
}

impl Notification {
    pub fn dispatch(self, world: &World, client: Option<&mut Client>) -> Result<(), CallError> {
        match self {
            Self::DirectClient { event, args } => {
                if let Some(client) = client { client.notify(&event, args); }
                else { tracing::warn!(target: "infinity_server::db::outbox", event, "direct notification requires a client"); }
            }
            Self::Pilot { char_id, event, args } => world.notify_pilot(char_id, &event, args),
            Self::Sender { sender, event, args } => { if sender.send((event, args)).is_err() { tracing::warn!(target: "infinity_server::db::outbox", "postcommit notification sender closed"); } }
            Self::Gateway(notice) => world.notice_hub().dispatch(notice, |id| world.online_session(id)),
            Self::Sovereignty(publication) => crate::space::sovereignty::publish(world, publication),
            Self::ShipCosmetics(change) => crate::space::ship_cosmetics::publish(world, change),
            Self::SovUpgrades(snapshot) => {
                crate::space::upgrade_effects::queue(world, snapshot);
                crate::scheduler::wake();
            }
            Self::MercenaryDen(row,policy) => {
                world.post(row.system_id,move |s| {
                    if s.mercenary_den(row.item_id).is_some() {s.set_mercenary_den_policy(row.item_id,policy);s.update_mercenary_den(row);}
                });
            }
            Self::PersistentDebris{world,system,root} => {
                let publication=world.clone();
                world.post(system,move |s|s.defer(async move {
                    if let Err(error)=publication.publish_persistent_debris(root).await {
                        tracing::warn!(root,%error,"committed debris publication failed");
                    }
                }));
            }
        }
        Ok(())
    }

    /// Dispatch a direct client notification through `sender`, preserving other targets.
    /// A closed sender is logged and does not prevent later notifications.
    pub fn dispatch_sender(self, world: &World, sender: Option<&NotifyTx>) -> Result<(), CallError> {
        match self {
            Self::DirectClient { event, args } => {
                let Some(sender) = sender else { tracing::warn!(target: "infinity_server::db::outbox", "postcommit scene notification dropped"); return Ok(()) };
                if sender.send((event, args)).is_err() { tracing::warn!(target: "infinity_server::db::outbox", "postcommit notification sender closed"); }
                Ok(())
            }
            notification => notification.dispatch(world, None),
        }
    }
}

pub fn dispatch_world<T>(value: T, outbox: Outbox, world: &World) -> Result<T, CallError> {
    for entry in outbox.into_entries() {
        match entry {
            Effect::Notification(notification) => if let Err(error) = notification.dispatch(world, None) { tracing::warn!(target: "infinity_server::db::outbox", "postcommit notification failed: {error:?}"); },
            Effect::Operation(never) => match never {},
        }
    }
    Ok(value)
}
/// Deliver direct client notifications through a sender after commit.
pub fn dispatch_sender<T>(value: T, outbox: Outbox, world: &World, sender: Option<&NotifyTx>) -> Result<T, CallError> {
    for entry in outbox.into_entries() {
        match entry {
            Effect::Notification(notification) => if let Err(error) = notification.dispatch_sender(world, sender) { tracing::warn!(target: "infinity_server::db::outbox", "postcommit notification failed: {error:?}"); },
            Effect::Operation(never) => match never {},
        }
    }
    Ok(value)
}


pub fn dispatch_client<T>(value: T, outbox: Outbox, client: &mut Client) -> Result<T, CallError> {
    let world = client.world.clone();
    for entry in outbox.into_entries() {
        match entry {
            Effect::Notification(notification) => if let Err(error) = notification.dispatch(&world, Some(&mut *client)) { tracing::warn!(target: "infinity_server::db::outbox", "postcommit notification failed: {error:?}"); },
            Effect::Operation(never) => match never {},
        }
    }
    Ok(value)
}

#[cfg(all(test, any(feature = "tests-combat", feature = "tests-content", feature = "tests-economy", feature = "tests-effects", feature = "tests-inventory", feature = "tests-lua", feature = "tests-runtime", feature = "tests-services", feature = "tests-ships", feature = "tests-skills", feature = "tests-slash", feature = "tests-social", feature = "tests-space", feature = "tests-storage")))] pub(crate) mod tests;
