//! Station-origin publication for a committed clone jump.
//!
//! The source is a station, so this path has no outgoing ship or source actor.
//! It publishes the capsule recorded by the arrival receipt when the character,
//! capsule and system still match. A later change makes that receipt
//! inadmissible and cannot be patched onto a replacement.

use std::sync::Arc;

use infinity_storage::dao::characters::clones::{self as clones, ArrivalRow};
use infinity_storage::Executor;
use infinity_service::call::CallError;
use crate::space::World;
use infinity_core::session::OnlineSession;

use super::{CommittedOld, CommittedTarget, CommittedTransition};

/// Destination actor admission sampled before the business transaction.
///
/// It carries the actor incarnation that will publish (`gate`) and the
/// connection identity that was current before the jump (`session`), so the
/// publication can fence a restarted actor or a replacement login instead of
/// re-reading either after COMMIT. Only [`Admission::capture`] mints it.
#[derive(Clone)]
pub(crate) struct Admission {
    system: i64,
    session: OnlineSession,
    client: i64,
    gate: Arc<tokio::sync::Mutex<()>>,
    admission: crate::space::containment::ActorAdmission,
}

impl Admission {
    /// Capture the live destination actor and the pre-jump session. This reads
    /// no database row and takes no lock, so it runs before the first character
    /// or item lock.
    pub(crate) fn capture(world: &World, system: i64, session: OnlineSession, client: i64) -> Result<Self, CallError> {
        if session.character_id <= 0 { return Err(CallError::Internal(anyhow::anyhow!("destination session has no character"))); }
        let handle = world.running(system).ok_or_else(|| CallError::Internal(anyhow::anyhow!("destination system actor unavailable")))?;
        let admission = world.admission(system).map_err(|_| CallError::Internal(anyhow::anyhow!("destination system actor retiring")))?;
        Ok(Self { system, session, client, gate: handle.gate.clone(), admission })
    }

    /// The destination system this admission was captured for.
    pub(crate) fn system(&self) -> i64 { self.system }

    /// The connection session that was current before the jump.
    pub(crate) fn session(&self) -> &OnlineSession { &self.session }

    /// Refuse when the captured destination actor has failed or a replacement
    /// actor is now running. The caller holds this actor's checkpoint gate, so
    /// an actor restart cannot slip between the check and the first SQL lock.
    pub(crate) fn check(&self, world: &World) -> Result<(), CallError> {
        self.admission.check().map_err(|error| CallError::Internal(anyhow::anyhow!(error)))?;
        let current = world.running(self.system).ok_or_else(|| CallError::Internal(anyhow::anyhow!("destination system actor unavailable")))?;
        if !Arc::ptr_eq(&current.gate, &self.gate) { return Err(CallError::Internal(anyhow::anyhow!("destination actor was replaced"))); }
        Ok(())
    }
}

/// Publish the capsule prepared before commit. The receipt identifies the
/// original result; this does not build another ship after commit.
pub(crate) async fn publish(world: &World, arrival: &ArrivalRow, prepared: crate::services::ship::balls::PreparedShip, character: i64, admitted: Admission) -> Result<(), CallError> {
    admitted.check(world)?;
    if admitted.system != arrival.solar_system_id { return Err(CallError::Internal(anyhow::anyhow!("clone arrival system changed"))); }
    // The session the client already applied for this jump, derived from the
    // captured connection identity. A replacement login or a later change no
    // longer equals it, so the publication is refused rather than patched on.
    let mut expected = admitted.session;
    expected.ship_id = Some(arrival.capsule_id);
    expected.station_id = None;
    expected.system_id = Some(arrival.solar_system_id);
    let client = admitted.client;
    let transition = CommittedTransition { old: Some(CommittedOld::StationOrigin), target: CommittedTarget { id: arrival.capsule_id, sampled_position: [arrival.x, arrival.y, arrival.z], prepared, pilot: Some((client, character)), existing: None }, character, expected: Some(expected), fresh: true, actor_gate: Some(admitted.gate) };
    world.apply_committed_transition(arrival.solar_system_id, transition).await.map_err(CallError::Internal)
}

/// The receipt is admissible only while the character still boards its capsule.
pub(crate) async fn current(ex: &(impl Executor + ?Sized), character: i64) -> Result<Option<ArrivalRow>, infinity_storage::Error> {
    clones::current_arrival(ex, character).await
}
