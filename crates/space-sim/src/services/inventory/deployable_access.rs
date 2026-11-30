//! Owner access proof for a published Mobile Homes depot inside one live
//! system actor. A `DepotObserved` is one actor turn's authority: the sampled
//! lifecycle phase and expiry, the caller's surface gap, the deployed type's
//! ranges and the exact deployment identity every renew binds. Every reader,
//! writer and refit consumes the same `admit` rule instead of re-deriving
//! owner, distance and phase per call site. An admission never freezes the
//! lifecycle: a write admitted before a hit completes normally, and the next
//! fresh request re-proves everything.

use crate::space::{System, World};
use crate::services::ship::deployables::{PHASE_ACTIVE, PHASE_DEPLOYING, PHASE_REINFORCED};

/// What one request intends against a depot root.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::services) enum DepotCapability {
    /// List contents or read container metadata.
    Read,
    /// Move items out of the depot, or restack inside its own bay.
    Take,
    /// Move items into the depot from a foreign source.
    Add,
    /// Refit through the depot's fitting service.
    Refit,
}

/// One actor turn's facts for a depot root: the sampled phase, deadline and
/// deployment identity, the caller's surface gap, the live condition flag and
/// the deployed type's own ranges.
#[derive(Clone, Copy, Debug)]
pub(in crate::services) struct DepotObserved {
    pub item_id: i64,
    pub phase: &'static str,
    pub phase_ready_at: i64,
    pub expires_at: i64,
    /// Ship-to-depot surface distance; may be negative on hull overlap.
    pub gap_m: f64,
    pub access_range_m: f64,
    pub fitting_range_m: f64,
    /// The combat record is in its live phase; a dying or pending one refuses.
    pub live_condition: bool,
    /// A phase claim or terminal already owns the lifecycle; access is refused.
    pub access_blocked: bool,
    pub owner_id: i64,
    pub deployment_id: i64,
    pub epoch: i64,
    pub automatic: bool,
}

/// Sample one depot root inside the actor. `pilot_pos`/`pilot_radius` are the
/// caller's own ball facts so a single turn can sample many depots against the
/// same ship position. A missing deployable, profile, ball or position yields
/// `None`, never a fabricated empty fact, and every gate treats it as refusal.
pub(in crate::services) fn sample(s: &System, depot: i64, pilot_pos: [f64; 3], pilot_radius: f64) -> Option<DepotObserved> {
    let row = s.deployable(depot)?;
    let profile = row.depot.or_else(|| row.tractor.as_ref().map(|tractor| tractor.access_profile()))?;
    let (ball, pos) = (s.ball(depot)?, s.sample_position(depot)?);
    if !ball.radius.is_finite() || ball.radius < 0.0 || !pos.iter().all(|v| v.is_finite()) { return None; }
    let gap = crate::space::dist(pilot_pos, pos) - pilot_radius - f64::from(ball.radius);
    gap.is_finite().then_some(DepotObserved {
        item_id: depot,
        phase: row.current.phase,
        phase_ready_at: row.current.phase_ready_at,
        expires_at: row.current.expires_at,
        gap_m: gap,
        access_range_m: profile.access_range_m,
        fitting_range_m: profile.fitting_range_m,
        live_condition: matches!(s.combat_phase(depot), Some(crate::space::combat::CombatPhase::Live)),
        access_blocked: row.lifecycle_owned(),
        owner_id: ball.owner_id,
        deployment_id: row.deployment_id,
        epoch: row.epoch,
        automatic: row.tractor.is_some(),
    })
}

/// The depot's own rules for one sampled fact set, mirroring
/// `validateMobileDepotSpaceAccess`: owner only, in range, live condition and
/// unexpired, and live unless the capability is a reinforced-legal read or
/// take. A `deploying` depot whose activation countdown already elapsed counts
/// as active, matching upstream's `activateAtMs <= now`, even before this
/// actor's fold lands.
pub(in crate::services) fn admit(observed: &DepotObserved, character: i64, capability: DepotCapability, now: i64) -> bool {
    if observed.owner_id != character || observed.access_blocked
        || !observed.live_condition || observed.expires_at <= now { return false; }
    if observed.automatic && matches!(capability, DepotCapability::Add | DepotCapability::Refit) { return false; }
    let live = observed.phase == PHASE_ACTIVE
        || (observed.phase == PHASE_DEPLOYING && observed.phase_ready_at <= now);
    let (allowed, range) = match capability {
        DepotCapability::Read | DepotCapability::Take =>
            (live || observed.phase == PHASE_REINFORCED, observed.access_range_m),
        DepotCapability::Add => (live, observed.access_range_m),
        DepotCapability::Refit => (live, observed.fitting_range_m),
    };
    allowed && range.is_finite() && range >= 0.0 && observed.gap_m <= range
}

/// The caller's ship ball inside `s`, or `None` when the session's ship cannot
/// be measured. Shared by every admission turn in this module and by
/// `Reachability::refresh_depots`.
pub(in crate::services) fn pilot_measure(s: &System, ship: i64, character: i64) -> Option<(f64, [f64; 3])> {
    if s.pilot_ball(character).is_none_or(|pilot| pilot.id != ship) { return None; }
    let (pilot, pilot_pos) = (s.ball(ship)?, s.sample_position(ship)?);
    if !pilot.radius.is_finite() || pilot.radius < 0.0 || !pilot_pos.iter().all(|v| v.is_finite()) { return None; }
    Some((f64::from(pilot.radius), pilot_pos))
}

/// The root identity the caller already read plus one actor turn's Read
/// admission: the ball the actor sees for the same item id must still match
/// that row's owner, type and system placement. The returned observation
/// carries the actor's own deployment identity (`deployment_id`/`epoch`),
/// which is what a later renew or reservation binds.
fn checked_root(s: &System, ship: i64, character: i64, system: i64, root: (i64, i32, i64, i64), now: i64) -> Option<DepotObserved> {
    let (item_id, type_id, owner_id, location_id) = root;
    if location_id != system { return None; }
    let (pilot_radius, pilot_pos) = pilot_measure(s, ship, character)?;
    let observed = sample(s, item_id, pilot_pos, pilot_radius)?;
    let ball = s.ball(item_id)?;
    if ball.owner_id != owner_id || ball.type_id != type_id { return None; }
    admit(&observed, character, DepotCapability::Read, now).then_some(observed)
}

/// A depot metadata read: one actor turn's sample, expected-root identity and
/// Read admission, with no renewal. GetItem, GetCapacity and metadata calls
/// consume this and never renew.
pub(in crate::services) async fn admit_read(
    world: &World, system: i64, ship: i64, character: i64,
    root: &infinity_storage::dao::items::loading::Item,
) -> Option<DepotObserved> {
    let root = (root.item_id, root.type_id, root.owner_id, root.location_id);
    world.with(system, move |s| {
        let now = infinity_core::time::filetime_now();
        checked_root(s, ship, character, system, root, now)
    }).await.flatten()
}

/// A depot open: one actor turn's sample, expected-root identity and Read
/// admission, and the same turn's renewal as the open's own effect. A root
/// that cannot accept the renewal is refused rather than opened stale. The
/// caller completes every fallible load and filter first, so this admission
/// always lands on a view that will succeed.
pub(in crate::services) async fn admit_open(
    world: &World, system: i64, ship: i64, character: i64,
    root: &infinity_storage::dao::items::loading::Item,
) -> Option<DepotObserved> {
    let root = (root.item_id, root.type_id, root.owner_id, root.location_id);
    world.with(system, move |s| {
        let now = infinity_core::time::filetime_now();
        let observed = checked_root(s, ship, character, system, root, now)?;
        if !observed.automatic { s.renew_depot(observed.item_id, observed.deployment_id, observed.epoch, now)?; }
        Some(observed)
    }).await.flatten()
}

/// Renew one proven depot access after a committed mutation. The actor's
/// dirty `expires_at` is the whole effect: the joint checkpoint materializes
/// the deadline and its durable expiry job in one commit, so no caller-side
/// SQL is needed. The identity comes from the sampled proof itself, so a
/// replaced deployment or a stale admission can never renew a different root.
/// A depot the actor cannot renew (absent, fenced, already due) is a no-op,
/// never an error.
pub(in crate::services) async fn renew(world: &World, system: i64, observed: &DepotObserved) -> bool {
    if observed.automatic {
        let (item, deployment) = (observed.item_id, observed.deployment_id);
        world.with(system, move |s| s.automatic_tractor_cargo_changed(item, deployment)).await;
        return false;
    }
    let (item, deployment_id, epoch) = (observed.item_id, observed.deployment_id, observed.epoch);
    world.with(system, move |s| {
        let now = infinity_core::time::filetime_now();
        s.renew_depot(item, deployment_id, epoch, now).is_some()
    }).await.unwrap_or(false)
}
