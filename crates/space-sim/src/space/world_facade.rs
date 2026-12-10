//! Small `World` accessors for pilot presence, notification and the rare-law fence.
//! Session and notification routing come from the process-local `Pilots` registry; the
//! database remains authoritative for persisted character and corporation state.
//! Committed security/standing notices also publish their scalar to resident
//! faction-police policy; a matching offline generation retires its pursuit.
use super::*;

impl World {
    /// Running actors as (system, incarnation). The incarnation is the actor
    /// state address, so a replacement actor never matches an old claim.
    pub(crate) fn running_handles(&self) -> Vec<(i64, u64)> {
        infinity_core::poison::lock_or_exit(self.systems.lock()).iter()
            .filter(|(_, handle)| !handle.is_closed())
            .map(|(id, handle)| (*id, Arc::as_ptr(&handle.state) as u64))
            .collect()
    }
    pub fn fighters(&self) -> &Arc<crate::services::fighters::owned::Owner> { &self.fighters }
    pub fn fighters_close_public(&self) { self.fighters.close_public(); }
    pub async fn fighters_drain(&self) { self.fighters.close_internal(); self.fighters.close_and_drain().await; }
    pub(crate) fn notice_hub(&self) -> crate::gateway::notices::NoticeHub { self.notice_hub.clone() }
    pub(crate) fn progress_registry(&self) -> &crate::progress::Registry { &self.progress_registry }
    pub(crate) fn shared(&self) -> Option<Arc<Self>> { self.weak.upgrade() }
    pub fn sde(&self) -> &Arc<infinity_sde::Sde> { &self.sde }
    pub(crate) fn db(&self) -> &Db { &self.db }
    pub fn register_pilot(&self, char_id: i64, tx: NotifyTx) { self.pilots.register_pilot(char_id, tx); }
    pub(crate) fn unregister_pilot_generation(&self, char_id: i64, session_id: Option<i64>) -> bool {
        // Closed transport channels still own an offline cleanup obligation.
        let session = infinity_core::poison::lock_or_exit(self.pilots.notify.lock())
            .get(&char_id).and_then(|entry| entry.session.clone());
        let removed = self.pilots.unregister_pilot_generation(char_id, session_id);
        if removed {
            if let Some(session) = session {
                if let (Some(system), Some(ship)) = (session.system_id, session.ship_id) {
                    self.post(system, move |s| crate::services::crimewatch::police::departed(s, ship));
                }
            }
        }
        removed
    }
    pub(crate) fn set_online_session(&self, char_id: i64, session: Option<infinity_core::session::OnlineSession>) {
        self.pilots.set_online_session(char_id, session);
    }
    pub(crate) fn set_corp_account_key(&self, char_id: i64, session_id: i64, corporation_id: Option<i64>, key: i32) {
        self.pilots.set_corp_account_key(char_id, session_id, corporation_id, key);
    }
    pub(crate) fn online_session(&self, char_id: i64) -> Option<infinity_core::session::OnlineSession> { self.pilots.online_session(char_id) }
    pub(crate) fn replace_online_session(&self, character: i64, expected: Option<&infinity_core::session::OnlineSession>, next: Option<infinity_core::session::OnlineSession>) -> bool { self.pilots.replace_online_session(character, expected, next) }
    pub(crate) fn station_guests(&self, station_id: i64) -> Vec<infinity_core::session::OnlineSession> { self.pilots.station_guests(station_id) }
    pub(crate) fn online_sessions(&self) -> Vec<infinity_core::session::OnlineSession> { self.pilots.online_sessions() }
    pub fn is_online(&self, char_id: i64) -> bool { self.pilots.is_online(char_id) }
    pub fn online_pilots(&self) -> Vec<i64> { self.pilots.online_pilots() }
    pub fn notify_pilot(&self, char_id: i64, name: &str, args: Vec<Value>) {
        crate::services::crimewatch::police::changed(self, char_id, name, &args);
        self.pilots.notify_pilot(char_id, name, args);
    }
    pub(crate) fn law_fence(&self) -> Arc<tokio::sync::RwLock<()>> { self.law.clone() }
    pub(crate) fn jetcan_ready(&self, character: i64, session: i64, now: i64) -> bool {
        self.pilots.jetcan_ready(character, session, now)
    }
    pub(crate) fn commit_jetcan(&self, character: i64, session: i64, deadline: i64) {
        self.pilots.commit_jetcan(character, session, deadline);
    }
}
