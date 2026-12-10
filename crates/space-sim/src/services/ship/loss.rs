//! Destroys a player ship and replaces it in one database transaction: the
//! single validated assembled frigate parked in the ship's frigate escape bay
//! keeps its own item ID, fitting, cargo and persistent state, and a new
//! capsule is created only when the bay holds no eligible survivor. The
//! transaction has no client RPC or runtime mutation: the ship's remaining
//! active contents closure at any depth, its reservations, charges, banks and
//! mutable attachments are consumed, while killmails, insurance and characters
//! are guarded or updated through their services, then ShipLost is handed to
//! the post-commit runtime dispatcher. The hidden tactical-mode item and its
//! timing row are deleted with the closure but never listed in the killmail,
//! valuation or recovery manifests. Preparation discovers carried-clone owners
//! before character locks, then fences the closure, intersecting reservations
//! and external ancestry in one item union and freezes the original source;
//! destruction consumes that proof in the same transaction, and snapshot
//! drift aborts the attempt for the bounded
//! whole-transaction retry. Client-visible work is limited to replacing the
//! existing session and observing the resulting space membership; an escaping
//! frigate keeps only its persisted state, so runtime heat and active cycles
//! are not promised. A piloted capsule-group hull additionally dies with its
//! unprotected active augmentation rows, leaves a named physical corpse and
//! respawns through the medical home station in the same transaction.
//! An admitted ordinary Abyss loss uses the same medical lock union and home
//! rebirth for a hull and its body together, with no escape-bay or space capsule.
//! Its exact frozen member identity becomes lost in that same transaction.
use infinity_core::consts::{FLAG_FRIGATE_ESCAPE_BAY, IX_FLAG, IX_LOCATION_ID, TYPE_CAPSULE};
use infinity_storage::dao::{characters::selection, items::{boarding, creation, loading::ItemQuery, ship as item_dao}};
use {infinity_storage::Executor, crate::db::outbox::{Outbox, SourceKey}};
use crate::lua::events::GameEvent;
use infinity_service::{call::{db_err, CallError}, identity::Identity, items::load_items};
use crate::services::{combat::damage::DamageSource,
    effects::online::{OnlineChanged, OnlineFences},
    inventory::{holds::{self, CapacityLimit}, hold_storage}};
use marshal::Value;
use std::sync::Arc;
use crate::{db::Db, space::World};
use infinity_sde::Sde;
pub(crate) mod facts;
pub(crate) mod medical;
pub(crate) mod drops;
mod corpse;
pub(in crate::services) mod manifest;

/// Decode the canonical inventory notification so snapshot drift keeps its stale contract.
fn is_inventory_drift(error: &CallError) -> bool {
    matches!(error, CallError::User { msg, dict } if msg == infinity_core::messages::MSG_CUSTOM_NOTIFY
        && dict.len() == 1 && dict[0].0 == "notify"
        && matches!(&dict[0].1, Value::Unicode(_))
        && dict[0].1.as_text().as_deref() == Some(infinity_core::messages::ITEM_NOT_AT_ORIGINAL_LOCATION))
}

/// Presence preparation releases its market guard before online registration.
/// Registration can therefore occur between the actor-turn check and mutation.
pub(in crate::services) async fn publish_loss(identity: &Identity, db: &Db, world: &World, sde: &Arc<Sde>,
    outcome: LossOutcome, token: u64, generation: u64, expected: Option<infinity_core::session::OnlineSession>) -> Result<bool, CallError> {
    let ship = identity.ship_id.ok_or_else(|| CallError::Internal(anyhow::anyhow!("missing lost ship")))?;
    let system = identity.system_id.ok_or_else(|| CallError::Internal(anyhow::anyhow!("missing loss system")))?;
    let character = identity.char_id;
    crate::services::fighters::prepare::retire_controller(db, world, system, ship, token, generation).await?;
    let mut next = expected.clone();
    if let Some(session) = &mut next {
        session.ship_id = Some(outcome.replacement_ship);
        if let LossDestination::Home(home) = &outcome.destination {
            session.station_id = Some(home.station_id);
            session.system_id = Some(home.solar_system_id);
        }
    }
    // A committed database loss may refresh only the captured session. The
    // native token/generation is checked after this guarded CAS so a stale
    // completion cannot leave a matching old session pointing at the lost hull.
    // One cold read fence covers the replacement's law reads and its install
    // below, so the new hull never resides with unconfirmed law.
    let cold = crate::services::crimewatch::law::LawCold::acquire(world).await;
    let prepared = if matches!(outcome.destination, LossDestination::Home(_)) {
        None
    } else {
        let mut prepared = super::balls::selected(identity, db, world, sde, Some(system),
            expected.as_ref().and_then(|s| s.alliance_id), outcome.replacement_ship, outcome.position).await?;
        super::balls::bind_law(&mut prepared, world, &cold).await?;
        Some(prepared)
    };
    let arrival = match &outcome.destination {
        LossDestination::Fleet(arrival) => Some(arrival.clone()),
        _ => None,
    };
    if world.online_session(character) != next
        && !world.replace_online_session(character, expected.as_ref(), next.clone()) {
        let current_session = world.online_session(character).map(|s| s.session_id);
        let expected_session = expected.as_ref().map(|s| s.session_id);
        tracing::warn!(target: "infinity_server::services::ship::loss", character, ship, ?expected_session, ?current_session, "committed loss session is stale");
        return Ok(false);
    }
    let expected_session = expected.as_ref().map(|s| s.session_id);
    world.with(system, move |s| {
        if !s.combat_session_current(character, next.as_ref()) {
            let current_session = s.combat_session_id(character);
            tracing::warn!(target: "infinity_server::services::ship::loss", character, ship, ?expected_session, ?current_session, "committed loss session is stale");
            return false;
        }
        if s.combat_phase(ship) != Some(crate::space::combat::CombatPhase::Dying { token })
            || s.combat_membership_generation(ship) != Some(generation) { return false; }
        // Capture the informed ego ticket before destruction so the queued
        // exit still reaches the old binding and its handoff can re-aim it.
        let Some(departed) = s.capture_ball(ship) else { return false };
        if s.destroy_ball(ship).is_none() { return false; }
        s.finalize_dying(ship, token, generation);
        if let Some(prepared) = prepared {
            prepared.install(s, |s, ball| s.add_loss_replacement(departed, ball, next));
            if let Some(arrival) = arrival { s.install_recloner_arrival(arrival); }
        }
        true
    }).await.ok_or_else(|| CallError::Internal(anyhow::anyhow!("system actor stopped after committed loss")))
}

#[derive(Clone)]
pub(in crate::services) struct LossInput {
    pub position: [f64; 3],
    pub source: DamageSource,
    pub lethal_at: i64,
    pub contributions: Vec<crate::space::combat::ContributionEntry>,
    pub victim: crate::lua::events::combat::CombatEntity,
    pub context: infinity_service::facts::FactContext,
    pub conflict: crate::lua::events::combat::ConflictKind,
    pub pending: Arc<facts::PlayerLossContext>,
    /// The immortal lethal-time recloner capture: `None` for an unqualified
    /// victim, `Some` (possibly empty) for a mapped piloted capsule.
    pub recloner: Option<crate::space::recloner::ReclonerAtDeath>,
}

/// Where the replacement hull appears. `Space` is the ordinary in-space
/// capsule (unpiloted/escape survivor); `Home` is the home-station medical
/// rebirth; `Fleet` is a tactical recloner arrival beside its carrier, whose
/// receipt identifies the same committed arrival for reconciliation.
#[derive(Clone)]
pub(in crate::services) enum LossDestination {
    Space,
    Home(infinity_social::character::home_station::Station),
    Fleet(infinity_storage::dao::characters::clones::ArrivalRow),
}

#[derive(Clone)]
pub(in crate::services) struct LossOutcome {
    pub replacement_ship: i64,
    pub(in crate::services) destination: LossDestination,
    pub position: [f64; 3],
}

impl LossOutcome {
    /// The old optional Home tuple the internal loss wire finisher still sends;
    /// a wire projection, not a second destination model.
    pub(crate) fn home_projection(&self) -> Option<(i64, i64, i64, i64)> {
        match &self.destination {
            LossDestination::Home(home) => Some((home.station_id, home.solar_system_id, home.constellation_id, home.region_id)),
            LossDestination::Space | LossDestination::Fleet(_) => None,
        }
    }
}

/// Capture the ship's complete active contents closure, the reservations
/// intersecting it and the ancestry of every physical external reservation
/// source, then acquire the whole request set once through the shared
/// hull-then-nonhull helper. A `Some` body owner merges the owner's medical
/// lock set into the same single acquisition. Any change to those snapshots
/// after fencing aborts
/// the attempt with a retryable stale-snapshot conflict; a missing root has no
/// closure and is an idempotent no-loss. Already-absent external sources stay
/// an absence fact, never a refusal or a lock request.
pub(crate) struct LossItems<'tx> {
    pub(in crate::services) locks: infinity_storage::dao::items::parent_locks::LockedItems<'tx>,
    pub(in crate::services) carriers: crate::services::clones::carrier::CarrierPreparation,
    original: Vec<infinity_storage::dao::items::parent_locks::Parent>,
}

pub(crate) async fn lock_loss_items<'tx>(
    ex: &'tx (impl Executor + ?Sized), sde: &infinity_sde::Sde, ship: i64,
    participant: Option<i64>, body_owner: Option<i64>, award_hull: Option<i64>,
    recloner: Option<&crate::services::clones::recloner::Candidates>,
    settlement_requests: &[infinity_storage::dao::items::parent_locks::LockRequest],
) -> Result<Option<LossItems<'tx>>, CallError> {
    use infinity_storage::dao::items::parent_locks::{LockRequest, LockStrength};
    let stale = || db_err(infinity_storage::Error::StaleSnapshot("loss snapshot changed"));
    let closure = infinity_storage::dao::items::inventory::descendants(ex, &[ship]).await.map_err(db_err)?;
    if !closure.contains(&ship) { return Ok(None); }
    let captured = infinity_storage::dao::items::parent_locks::capture(ex, &closure).await.map_err(db_err)?;
    let hosts: Vec<_> = captured.iter().filter(|row| row.singleton && row.quantity == 1 && row.jump_clone_id.is_none()
        && sde.types.get(row.type_id).and_then(|ty| ty.category_id) == Some(infinity_core::consts::CATEGORY_SHIP))
        .map(|row| row.item_id).collect();
    let controlled = infinity_storage::dao::items::fighters::controlled_by(ex, &hosts).await.map_err(db_err)?;
    let carriers = crate::services::clones::carrier::CarrierPreparation::capture_tx(ex, sde, &hosts).await.map_err(|error| match error {
        CallError::User { .. } => stale(), error => error,
    })?;
    let mut characters = carriers.character_ids().to_vec();
    characters.extend(participant);
    if let Some(recloner) = recloner { characters.extend_from_slice(&recloner.captains); }
    characters.sort_unstable();
    characters.dedup();
    for character in characters { selection::lock_character(ex, character).await.map_err(db_err)?; }
    let reservations = infinity_storage::dao::items::pending_reloads::intersecting(ex, &closure).await.map_err(db_err)?;
    let mut physical_sources: Vec<i64> = reservations.iter().map(|row| row.source_location_id)
        .filter(|id| !closure.contains(id) && !crate::services::items::is_static_location(sde, *id)).collect();
    physical_sources.sort_unstable();
    physical_sources.dedup();
    let mut source_lineages = Vec::with_capacity(physical_sources.len());
    for source in &physical_sources {
        source_lineages.push((*source, infinity_storage::dao::items::deliveries::ancestry(ex, *source).await.map_err(db_err)?));
    }
    let mut requests: Vec<_> = closure.iter().map(|&item_id| LockRequest { item_id, strength: LockStrength::Update }).collect();
    requests.extend(controlled.iter().map(|&item_id| LockRequest { item_id, strength: LockStrength::Update }));
    requests.extend_from_slice(carriers.item_requests());
    for (_, ancestry) in &source_lineages {
        requests.extend(infinity_service::items::custody::parent_requests(sde,
            ancestry.iter().map(|row| (row.item_id, row.type_id)), LockStrength::Update, LockStrength::Share)?);
    }
    for (source, ancestry) in &source_lineages {
        if ancestry.iter().any(|row| row.item_id == *source) {
            requests.push(LockRequest { item_id: *source, strength: LockStrength::Update });
        }
    }
    if let Some(owner) = body_owner {
        requests.extend(medical::body_lock_requests(ex, owner).await?);
    }
    if let Some(recloner) = recloner { requests.extend_from_slice(&recloner.requests); }
    requests.extend_from_slice(settlement_requests);
    let optional = award_hull.filter(|id| !requests.iter().any(|request| request.item_id == *id));
    if let Some(item_id) = award_hull { requests.push(LockRequest { item_id, strength: LockStrength::Update }); }
    let locks = infinity_service::items::custody::lock_items(ex, sde, &requests, optional.as_slice())
        .await.map_err(|error| match error {
            error if is_inventory_drift(&error) => stale(),
            error => error,
        })?;
    carriers.revalidate_tx(&locks).map_err(|error| match error { CallError::User { .. } => stale(), error => error })?;
    carriers.revalidate_set_tx(ex).await.map_err(|error| match error { CallError::User { .. } => stale(), error => error })?;
    // Post-fence revalidation: the closure and reservation facts observed before
    // any item lock must still hold, while reservation rows completed
    // legitimately in between may be gone. Everything else is drift.
    let current_reservations = infinity_storage::dao::items::pending_reloads::intersecting(ex, &closure).await.map_err(db_err)?;
    if infinity_storage::dao::items::inventory::descendants(ex, &[ship]).await.map_err(db_err)? != closure
        || captured.iter().any(|old| !locks.row(old.item_id).is_some_and(|row|
            row.type_id == old.type_id && row.owner_id == old.owner_id && row.location_id == old.location_id
                && row.flag_id == old.flag_id && row.quantity == old.quantity && row.singleton == old.singleton
                && row.jump_clone_id == old.jump_clone_id))
        || current_reservations.iter().any(|row| !reservations.contains(row)) {
        return Err(stale());
    }
    if infinity_storage::dao::items::fighters::controlled_by(ex, &hosts).await.map_err(db_err)? != controlled {
        return Err(stale());
    }
    // A captured physical source's ancestry must survive the fence exactly: a
    // changed or vanished source, and an initially absent source that
    // appeared, are both snapshot drift. A still-empty absence fact is valid.
    for (source, ancestry) in &source_lineages {
        if infinity_storage::dao::items::deliveries::ancestry(ex, *source).await.map_err(db_err)? != *ancestry {
            return Err(stale());
        }
    }
    infinity_storage::dao::combat::lock_related(ex, ship, &closure, &locks).await.map_err(db_err)?;
    let fenced = infinity_storage::dao::items::pending_reloads::intersecting(ex, &closure).await.map_err(db_err)?;
    if fenced.iter().any(|row| !reservations.contains(row)) { return Err(stale()); }
    // An external surviving weapon hull is never locked: its reservation is
    // destroyed with the closure it sources. A physical external source is
    // covered by its captured write lock or by its revalidated absence fact.
    for row in &fenced {
        if closure.contains(&row.ship_id) && !locks.is_write_locked(row.ship_id) {
            return Err(stale());
        }
        if closure.contains(&row.source_location_id)
            || crate::services::items::is_static_location(sde, row.source_location_id) {
            continue;
        }
        let captured_absent = source_lineages.iter()
            .find(|entry| entry.0 == row.source_location_id)
            .is_some_and(|(_, ancestry)| ancestry.is_empty());
        if !captured_absent && !locks.is_write_locked(row.source_location_id) {
            return Err(stale());
        }
    }
    Ok(Some(LossItems { locks, carriers, original: captured }))
}

/// The checked preconditions of one piloted loss: the victim character lock is
/// held, the ship's type and capsule facts match the admitted victim, the
/// complete contents/reservation/medical lock union is acquired, the victim is
/// still current and not yet killmailed, and the original physical source is
/// frozen under those locks. The destruction step consumes this proof instead
/// of reading or locking any of it again.
pub(crate) struct PreparedPlayerLoss<'tx> {
    ship_type: i32,
    capsule: bool,
    items: LossItems<'tx>,
    source: infinity_storage::dao::repairable_ship::LossSource,
    /// The winning tactical recloner settlement, resolved under the full lock
    /// union. `None` means Home rebirth (no mapper, no live usable facility or
    /// every candidate short of fuel).
    recloner: Option<crate::services::clones::recloner::Prepared>,
    abyssal: Option<infinity_storage::dao::abyssal::types::MemberKey>,
}

/// Prepare a real piloted victim inside the caller's transaction. `Ok(None)`
/// is the existing idempotent no-loss answer: a missing victim ship or type,
/// no remaining root closure, a victim no longer current, or one already
/// killmailed. Refusals and stale-snapshot conflicts keep their existing
/// meanings, so the bounded whole-transaction retry still applies.
pub(in crate::services) async fn prepare_player_loss<'tx, E: Send>(
    ex: &'tx (impl Executor + ?Sized), sde: &Arc<Sde>, identity: &Identity,
    input: &LossInput, fences: Option<&OnlineFences>,
    settlement: &crate::services::combat::loaded::Settlement, outbox: &mut Outbox<E>,
    abyssal: Option<infinity_storage::dao::abyssal::types::MemberKey>,
) -> Result<Option<PreparedPlayerLoss<'tx>>, CallError> {
    let (Some(ship), Some(system)) = (identity.ship_id, identity.system_id) else { return Ok(None) };
    if identity.char_id <= 0 || input.victim.character_id != Some(identity.char_id) || input.victim.item_id != ship {
        return Err(CallError::Internal(anyhow::anyhow!("loss victim identity mismatch")));
    }
    if let Some(key) = abyssal {
        let member = infinity_storage::dao::abyssal::members::get(ex, key.run_id, identity.char_id).await.map_err(db_err)?;
        let rooms = infinity_storage::dao::abyssal::rooms::list(ex, key.run_id).await.map_err(db_err)?;
        if !member.as_ref().is_some_and(|member| member.generation == key.generation && member.revision == key.revision
            && member.ship_id == ship && key.ship_id == ship && key.character_id == identity.char_id
            && member.state == infinity_storage::dao::abyssal::types::MemberState::Inside
            && rooms.iter().any(|room| Some(room.room) == member.room && room.system_id == system && room.generation == key.generation)) {
            return Err(db_err(infinity_storage::Error::StaleSnapshot("Abyss loss membership changed")));
        }
    }
    // The type read precedes lock-set formation so a capsule-group hull can
    // merge the owner's medical requests; the locked row is rechecked against
    // it and against the victim snapshot the caller fenced for.
    let Some(ship_type) = infinity_storage::dao::items::inventory::type_id(ex, ship).await.map_err(db_err)? else { return Ok(None) };
    let capsule = medical::is_capsule(sde, ship_type);
    let body_loss = capsule || abyssal.is_some();
    if body_loss && fences.is_none() {
        return Err(CallError::Internal(anyhow::anyhow!("capsule loss missing medical fences")));
    }
    if (!body_loss && fences.is_some()) || ship_type != input.victim.type_id {
        return Err(db_err(infinity_storage::Error::StaleSnapshot("loss snapshot changed")));
    }
    let award_hull = infinity_core::poison::lock_or_exit(input.pending.killmarks.lock()).candidate().map(|candidate| candidate.ship);
    // Discovery forms the candidate carrier/module/fuel lock requests before
    // the first item lock; only a mapped piloted capsule contributes them.
    let mut candidates = match (capsule && abyssal.is_none(), input.recloner.as_ref()) {
        (true, Some(at)) if !at.candidates.is_empty() => Some(crate::services::clones::recloner::discover(ex, sde, at, system).await?),
        _ => None,
    };
    let Some(items) = lock_loss_items(ex, sde, ship, Some(identity.char_id), body_loss.then_some(identity.char_id), award_hull, candidates.as_ref(), &settlement.item_requests()).await? else { return Ok(None) };
    let locks = &items.locks;
    if !locks.row(ship).is_some_and(|row| row.type_id == ship_type) {
        return Err(db_err(infinity_storage::Error::StaleSnapshot("loss snapshot changed")));
    }
    if !infinity_storage::dao::combat::victim_current(ex, identity.char_id, ship, system).await.map_err(db_err)? { return Ok(None); }
    if infinity_storage::dao::killmails::victim_exists(ex, ship).await.map_err(db_err)? { return Ok(None); }
    let key = crate::db::outbox::SourceKey::canonical("LossSettled", ship, 0);
    if crate::dao::progress::source(ex, "business", key.as_str()).await.map_err(db_err)?.is_some() { return Ok(None); }
    settlement.settle_in(ex, outbox).await?;
    if let Some(candidates) = &mut candidates { candidates.forget_spent(&settlement.removed_items()); }
    // Revalidate and plan the winner under the full union. A shortage falls to
    // the next candidate; malformed effective data or stale writes propagate.
    let audience = infinity_core::poison::lock_or_exit(input.pending.recloner_audience.lock()).clone();
    let recloner = match candidates.as_ref() {
        Some(candidates) => crate::services::clones::recloner::plan(ex, sde, candidates, identity.char_id, system, input.pending.arrival_at, audience.as_ref()).await?,
        None => None,
    };
    // The complete union is held here, so the original physical source is
    // frozen exactly once per attempt and never again by the destruction body.
    let source = facts::freeze_source(ex, &input.pending, infinity_storage::dao::repairable_ship::SourceKind::PilotedShip,
        ship, identity.char_id, ship_type, system, input.lethal_at, input.position).await?;
    Ok(Some(PreparedPlayerLoss { ship_type, capsule, items, source, recloner, abyssal }))
}

pub(in crate::services) async fn destroy_ship_in_transaction<X: From<OnlineChanged> + Send>(
    ex: &(impl infinity_social::skills::runtime::SkillExecutor + ?Sized), outbox: &mut Outbox<X>, identity: &Identity,
    sde: &Arc<Sde>, input: &LossInput, mut prepared: PreparedPlayerLoss<'_>,
    fences: Option<&OnlineFences>, loaded: &[infinity_storage::dao::items::charges::LoadedWrite],
    writers: &[crate::services::crimewatch::law::SecurityWrite],
) -> Result<(Option<LossOutcome>, Vec<(i64, f64)>), CallError> {
    let (Some(ship), Some(system)) = (identity.ship_id, identity.system_id) else { return Ok((None, Vec::new())) };
    let ship_type = prepared.ship_type;
    let capsule = prepared.capsule;
    let body_loss = capsule || prepared.abyssal.is_some();
    prepared.items.locks.refresh(ex).await.map_err(db_err)?;
    let locks = &prepared.items.locks;
    let source = &prepared.source;
    // The victim's own loaded absolute commits before the loss reads, values
    // and deletes the charge rows; a prior HP checkpoint or an already
    // committed fact frame never skips it.
    crate::services::combat::loaded::settle_in(ex, loaded).await?;
    // A non-capsule host may carry one assembled frigate in its escape bay:
    // the unique direct bay child, owned by the pilot, unoccupied and accepted
    // by the shared hold model on a host with positive effective capacity,
    // survives the loss under its own item ID and subtree. Uniqueness is
    // decided before eligibility; zero, multiple or ineligible candidates keep
    // the capsule outcome. The one capacity evaluation runs after the shared
    // preparation and root guards, so it takes the piloted-fit branch.
    let mut survivor = None;
    if !body_loss {
        let candidate = {
            let mut bay = locks.rows().iter().filter(|row| row.location_id == ship && row.flag_id == FLAG_FRIGATE_ESCAPE_BAY && row.jump_clone_id.is_none());
            match (bay.next(), bay.next()) {
                (Some(row), None) => Some((row.item_id, row.owner_id, row.type_id, row.singleton, row.quantity)),
                _ => None,
            }
        };
        if let Some((candidate, owner, type_id, singleton, quantity)) = candidate {
            let eligible = owner == identity.char_id
                && singleton && quantity == 1
                && holds::accepts(sde, FLAG_FRIGATE_ESCAPE_BAY, type_id)
                && boarding::unselected(ex, candidate).await.map_err(db_err)?
                && matches!(hold_storage::effective(ex, sde, identity.char_id, ship, FLAG_FRIGATE_ESCAPE_BAY).await?,
                    CapacityLimit::Finite(room) if room > 0.0);
            if eligible {
                // A validated survivor that refuses its guarded relocation
                // fails the whole loss; it never falls back to destruction or
                // a spawned capsule.
                if !item_dao::extract_escape_ship(ex, locks, ship, candidate, identity.char_id, type_id, system, input.position).await.map_err(db_err)? {
                    return Err(CallError::Internal(anyhow::anyhow!("escape-bay survivor relocation refused")));
                }
                let item = load_items(ex, sde, ItemQuery::Id(candidate)).await.map_err(db_err)?
                    .into_iter().next().ok_or_else(|| CallError::Internal(anyhow::anyhow!("escape-bay survivor unavailable")))?;
                outbox.notify_pilot(identity.char_id, "OnItemChange", vec![
                    infinity_service::items::item_row(&item),
                    infinity_service::items::item_change_dict([
                        (IX_LOCATION_ID, Value::Int(ship)),
                        (IX_FLAG, Value::Int(i64::from(FLAG_FRIGATE_ESCAPE_BAY))),
                    ]),
                    Value::None,
                ]);
                survivor = Some(item.item_id);
            }
        }
    }
    if let Some(survivor) = survivor {
        prepared.items.carriers.exclude_escaped(&prepared.items.original, survivor);
    }
    crate::services::clones::carrier::destroy_carried_tx(ex, outbox, sde, &prepared.items.carriers, locks,
        crate::services::clones::carrier::CarrierCloneLoss::HostLost, input.lethal_at).await?;
    let mut lost: super::super::crimewatch::Lost = Vec::new();
    let now = input.lethal_at;
    // A piloted capsule death deletes the unprotected active augmentation rows
    // in every case; only a Home rebirth additionally resolves the home
    // station. A mapped capsule with a usable live facility keeps its Home
    // resolution out of the transaction entirely.
    let mut body = None;
    let home = if body_loss {
        body = Some(infinity_social::skills::body_change::begin_loss_tx(ex, outbox, sde, identity.char_id, now, |item| {
            lost.push(super::super::crimewatch::LostItem { type_id: item.type_id, flag: item.flag_id,
                singleton: true, dropped: 0, destroyed: 1, contents: Vec::new() });
        }).await?);
        if prepared.recloner.is_some() { None } else { Some(infinity_social::character::home_station::home(ex, sde, identity.char_id).await?) }
    } else { None };
    let capture = crate::services::repairable_ship::recovery::capture_loss_in(
        ex, outbox, sde, locks, source, input.pending.recovery_seed).await?;
    let policy = input.pending.prepare_policy()?;
    let definitions = policy.ship_loss().ok_or_else(|| CallError::Internal(anyhow::anyhow!("invalid ship-loss policy domain")))?;
    let manifest = manifest::Manifest::capture(ex, sde, locks, ship, &capture.retained,
        input.pending.drop_seed, if capsule { 0.0 } else { definitions.drop_probability() }).await?;
    lost.extend(manifest.report(ship));
    let destroyed_value = manifest.destroyed_value(&sde.prices) + lost.iter()
        .filter(|item| item.flag == infinity_core::consts::FLAG_IMPLANT)
        .map(|item| sde.prices.get(item.type_id).map_or(0.0, |price| price.average) * item.destroyed as f64).sum::<f64>();
    if !destroyed_value.is_finite() || destroyed_value < 0.0 {
        return Err(CallError::Internal(anyhow::anyhow!("invalid destroyed loss value")));
    }
    let (killmail_id, _, prices, observed_at, shifted) = super::super::crimewatch::ship_lost_in(ex, outbox, &sde.prices, system, identity.char_id, identity.corp_id, ship, ship_type, &lost, &input.source, now, &input.contributions, writers, destroyed_value).await?;
    let contract = infinity_storage::dao::insurance::contract(ex, ship).await.map_err(db_err)?;
    let payout = infinity_economy::insurance::ship_destroyed_in(ex, outbox, sde, ship, now).await?;
    let valuation = facts::valuation(ship_type, &lost, &prices, observed_at, payout)?;
    let event = facts::events(outbox, ship, killmail_id, input.victim, input.context, now, input.conflict, &input.source, &input.contributions, valuation);

    let rights = infinity_core::poison::lock_or_exit(input.pending.rights.lock())
        .ok_or_else(|| CallError::Internal(anyhow::anyhow!("loss rights unavailable")))?;
    let debris = if capsule {
        corpse::create(ex, sde, ship, identity.char_id, system, input.position, now,
            killmail_id, definitions.debris_lifetime_seconds()).await?
    } else {
        manifest::create_debris(ex, sde, ship, ship_type, identity.char_id, system,
            input.position, now, killmail_id, &rights, definitions.debris_lifetime_seconds()).await?
    };
    manifest.settle_fighters(ex, now).await?;
    item_dao::delete_lost(ex, ship, &manifest.retained()).await.map_err(db_err)?;
    if !capsule {
        if let Some(debris) = debris { manifest.move_drops(ex, sde, debris.root).await?; }
    }
    crate::services::repairable_ship::recovery::finish_custody_in(ex, outbox, locks, &capture).await?;
    let plan = infinity_core::poison::lock_or_exit(input.pending.killmarks.lock()).clone();
    let killmark = plan.apply(ex, locks).await?;
    let mut refresh = None;
    let mut destination = LossDestination::Space;
    let replacement_ship = if let Some(survivor) = survivor {
        selection::set_ship(ex, identity.char_id, survivor).await.map_err(db_err)?;
        survivor
    } else if let Some(recloner) = prepared.recloner.as_ref() {
        let loss = body.take().ok_or_else(|| CallError::Internal(anyhow::anyhow!("capsule loss missing body loss")))?;
        let (capsule, body_refresh) = medical::rebirth_tx(ex, outbox, sde,
            fences.ok_or_else(|| CallError::Internal(anyhow::anyhow!("capsule loss missing medical fences")))?,
            identity, &medical::MedicalDestination::Fleet(recloner), now, loss).await?;
        refresh = Some(body_refresh);
        // The receipt was written in this transaction; read it back to carry
        // the same committed arrival into the prepared outcome.
        let arrival = infinity_storage::dao::characters::clones::current_arrival(ex, identity.char_id).await.map_err(db_err)?
            .ok_or_else(|| CallError::Internal(anyhow::anyhow!("recloner arrival receipt missing")))?;
        destination = LossDestination::Fleet(arrival);
        capsule
    } else if let Some(home) = home {
        let loss = body.take().ok_or_else(|| CallError::Internal(anyhow::anyhow!("capsule loss missing body loss")))?;
        let (capsule, body_refresh) = medical::rebirth_tx(ex, outbox, sde,
            fences.ok_or_else(|| CallError::Internal(anyhow::anyhow!("capsule loss missing medical fences")))?,
            identity, &medical::MedicalDestination::Home(&home), now, loss).await?;
        refresh = Some(body_refresh);
        destination = LossDestination::Home(home);
        capsule
    } else {
        let capsule = creation::positioned(ex, TYPE_CAPSULE, identity.char_id, system, input.position).await.map_err(db_err)?;
        infinity_storage::dao::items::ship_assembly::begin_new(ex, &[capsule]).await.map_err(db_err)?;
        selection::set_ship(ex, identity.char_id, capsule).await.map_err(db_err)?;
        capsule
    };
    if let Some(key) = prepared.abyssal {
        crate::services::abyssal::death::member_lost_in(ex, key, now).await?;
    }
    outbox.event_from(SourceKey::new("ShipLost", ship), GameEvent::ShipLost { char_id: identity.char_id, ship_id: ship, type_id: ship_type, system_id: system });
    let position = match &destination {
        LossDestination::Fleet(arrival) => [arrival.x, arrival.y, arrival.z],
        _ => input.position,
    };
    let outcome = LossOutcome { replacement_ship, destination, position };
    use infinity_storage::dao::killmails::loss::{Bounty, Insurance, PhysicalLoss, Replacement, SourceBinding, SourceKind};
    let replacement = match &outcome.destination {
        LossDestination::Space => Replacement::Space { ship: outcome.replacement_ship },
        LossDestination::Home(home) => Replacement::Home { ship: outcome.replacement_ship, station: home.station_id,
            system: home.solar_system_id, constellation: home.constellation_id, region: home.region_id },
        LossDestination::Fleet(arrival) => Replacement::Fleet { ship: outcome.replacement_ship,
            carrier_ship_id: arrival.carrier_ship_id, capsule_id: arrival.capsule_id,
            solar_system_id: arrival.solar_system_id, x: arrival.x, y: arrival.y, z: arrival.z },
    };
    let recovery = infinity_storage::dao::repairable_ship::source_proof(ex, source).await.map_err(db_err)?;
    let physical = PhysicalLoss {
        source: SourceBinding { kind: SourceKind::PilotedShip, owner: identity.char_id, ship_type, system,
            lethal_at: now, position: input.position, assembly: source.shape.assembly.map(|id| id.get()),
            incarnation: input.victim.incarnation },
        policy_namespace: policy.namespace().to_owned(), policy_version: policy.version().to_owned(),
        policy_fingerprint: *policy.fingerprint(), debris,
        recovery_group: recovery.group.map(|group| group.id.get()), replacement,
        insurance: match contract {
            Some(contract) if contract.end_date >= now => Insurance::Paid { owner: contract.owner_id, amount: payout },
            _ => Insurance::Void,
        },
        bounty: if input.source.attacker_id.is_some() { Bounty::Scheduled { destroyed_value } } else { Bounty::NotScheduled },
    };
    if !infinity_storage::dao::killmails::loss::seal(ex, killmail_id, &physical).await.map_err(db_err)? {
        return Err(CallError::Internal(anyhow::anyhow!("loss outcome seal refused")));
    }
    *infinity_core::poison::lock_or_exit(input.pending.expected_physical.lock()) = Some(physical);
    *infinity_core::poison::lock_or_exit(input.pending.prepared.lock()) = Some(facts::PreparedLoss { event, outcome: outcome.clone(), body: refresh, killmark });
    Ok((Some(outcome), shifted))
}

#[cfg(all(test, feature = "tests-ships"))] pub(crate) mod tests;
#[cfg(all(test, feature = "tests-lua"))]
#[path = "loss/tests/lua_acceptance.rs"]
mod lua_acceptance;
