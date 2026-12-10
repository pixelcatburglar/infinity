//! Tactical Capsuleer Recloner death selection and Fleet rebirth applied inside
//! the unique piloted-loss transaction.
//!
//! The actor captures the ordered same-system same-fleet candidates and the
//! dying pilot's mapper state at the lethal instant (`space::recloner`). This
//! module revalidates that capture against the durable carrier, module, fuel
//! stacks and current selected pilot before the unified item lock union, then
//! plans the whole fuel requirement per candidate in proximity order inside
//! the same transaction (`space::inventory::fuel`, hold order fleet hangar then
//! cargo). A typed shortage discards that candidate and tries the next; a
//! database or stale-stack fault propagates instead of becoming a Home
//! fallback. The winner creates one positioned standard capsule, sets the
//! medical destination with no station, records the recloner arrival receipt
//! and finishes the already-started body loss. No jump clone, wallet, cooldown
//! or second loss transaction participates.
use std::collections::BTreeMap;
use std::sync::Arc;

use infinity_storage::dao::characters::{clones::{self, ArrivalKind, ArrivalRow}, selection, ship as character_dao};
use infinity_storage::dao::items::{creation, loading::{Item, ItemQuery}, parent_locks::{LockRequest, LockStrength}, quantities::QuantityChange, ship_assembly};
use {infinity_storage::Executor, crate::db::outbox::Outbox};
use infinity_sde::Sde;
use crate::services::{effects::online::{OnlineChanged, OnlineFences}, inventory::fuel::{self, HoldOrder}}; use infinity_service::call::{db_err, notify_error, CallError}; use infinity_service::identity::Identity; use infinity_service::items::load_items;
use crate::space::recloner::{ReclonerAtDeath, ReclonerCandidate};
use infinity_core::consts::{RECLONER_ARRIVAL_PROTECTION, TYPE_CAPSULE};

/// One candidate that still had a durable live carrier at discovery time.
struct Candidate {
    carrier: i64,
    module: i64,
    pilot: i64,
    owner: i64,
    facility_serial: u64,
    ship_generation: u64,
    /// The activation stop flag and carrier incarnation this attempt registers
    /// against; both are synchronously vetoable owners of the shared decision.
    generation: Arc<std::sync::atomic::AtomicBool>,
    incarnation: Arc<crate::space::recloner::CarrierIncarnation>,
    fuel_quantity: f64,
    fuel_type: f64,
    /// The sampled landing point computed from the carrier's own position and
    /// radius plus the compiled surface gap.
    position: [f64; 3],
    /// The fuel stacks locked with the union; planning reads exactly this set
    /// so a newly appeared row never enters an unguarded spend.
    fuel_stacks: Vec<i64>,
}

/// Discovery before the first item lock: the carrier/module/fuel-stack lock
/// requests that join the loss union, plus the candidates whose durable owner,
/// location and selected pilot still hold. Stale candidates are skipped; the
/// transaction still revalidates each fact under the locks.
pub(crate) struct Candidates {
    pub(crate) requests: Vec<LockRequest>,
    /// Carrier owner/captain character IDs merged into the loss character lock
    /// union before the first item lock.
    pub(crate) captains: Vec<i64>,
    fuel_hold_order: [i32; 2],
    ordered: Vec<Candidate>,
}

impl Candidates {
    pub(crate) fn forget_spent(&mut self, spent: &[i64]) {
        for candidate in &mut self.ordered { candidate.fuel_stacks.retain(|id| !spent.contains(id)); }
    }
}

/// The winning candidate's settlement applied inside the loss transaction.
/// The admitted seal is already final by construction; no permission is
/// carried past this point, so the decision itself needs no field here.
pub(in crate::services) struct Prepared {
    pub(in crate::services) landing: crate::services::ship::loss::medical::ReclonerLanding,
    owner: i64,
    items: Vec<Item>,
    changes: BTreeMap<i64, QuantityChange>,
    audience: Option<crate::services::inventory::notifications::ResolvedAudience>,
}

/// Revalidate each captured candidate before the lock union and collect the
/// one lock set that covers every carrier, module and fuel stack.
pub(crate) async fn discover(ex: &(impl Executor + ?Sized), sde: &Sde, at: &ReclonerAtDeath, system: i64) -> Result<Candidates, CallError> {
    let mut requests = Vec::new();
    let mut captains = Vec::new();
    let mut ordered = Vec::new();
    for candidate in &at.candidates {
        let Some(carrier) = live_carrier(ex, sde, candidate, system).await? else { continue };
        let Some(module) = module_row(ex, sde, candidate.carrier, candidate.module, carrier.owner_id).await? else { continue };
        let stacks = load_items(ex, sde, ItemQuery::LocationOwnerFlags(carrier.item_id, carrier.owner_id, &at.fuel_hold_order)).await.map_err(db_err)?;
        requests.push(LockRequest { item_id: carrier.item_id, strength: LockStrength::Update });
        requests.push(LockRequest { item_id: module, strength: LockStrength::Update });
        for stack in &stacks { requests.push(LockRequest { item_id: stack.item_id, strength: LockStrength::Update }); }
        captains.push(carrier.owner_id);
        ordered.push(Candidate {
            carrier: carrier.item_id, module, pilot: candidate.pilot, owner: carrier.owner_id,
            facility_serial: candidate.facility_serial, ship_generation: candidate.ship_generation,
            generation: candidate.generation.clone(), incarnation: candidate.incarnation.clone(),
            fuel_quantity: candidate.fuel_quantity, fuel_type: candidate.fuel_type,
            position: candidate.position,
            fuel_stacks: stacks.iter().map(|stack| stack.item_id).collect(),
        });
    }
    captains.sort_unstable();
    captains.dedup();
    Ok(Candidates { requests, captains, ordered, fuel_hold_order: at.fuel_hold_order })
}
/// Plan the winner under the lock union. Each candidate is tried in proximity
/// order with a fresh attempt-local decision synchronously registered on its
/// activation, carrier incarnation and both live fleet seats; a typed
/// shortage, a failed registration or a veto before the seal moves to the
/// next candidate, while malformed effective fuel data and stale writes
/// propagate. `now` is the fixed arrival admission time used as the
/// protected-window origin across retries. A transaction retry re-runs this
/// whole body: decisions are never reused or reset across attempts.
pub(in crate::services) async fn plan(
    ex: &(impl Executor + ?Sized), sde: &Sde, candidates: &Candidates, victim: i64,
    system: i64, now: i64, audience: Option<&crate::services::inventory::notifications::Audience>,
) -> Result<Option<Prepared>, CallError> {
    let Some(destination) = sde.map.system(system) else { return Ok(None) };
    let (Some(constellation), Some(region)) = (destination.constellation_id, destination.region_id) else { return Ok(None) };
    for candidate in &candidates.ordered {
        // A fresh attempt-local decision synchronously bound to every owner:
        // the live activation generation, the carrier incarnation and both
        // fleet seats. A partial registration fails closed; dropping the
        // decision unlinks whatever was bound.
        let decision = Arc::new(crate::space::recloner::CandidateDecision::default());
        let Some(seats) = crate::services::fleets::recloner::seats(victim, candidate.pilot) else { continue };
        if !candidate.incarnation.register(candidate.facility_serial, candidate.ship_generation, &decision)
            || !crate::services::effects::lifecycle::register_recloner_candidate(candidate.module, candidate.pilot, &candidate.generation, &decision)
            || !crate::services::fleets::recloner::register(victim, candidate.pilot, &seats, &decision) { continue; }
        let Some(carrier) = live_carrier_owned(ex, sde, candidate).await? else { continue };
        // Recheck the carrier's system and the module's owner/fitted identity
        // under the union so a moved or refitted hull is skipped rather than
        // spending a stale stack set.
        if carrier.location_id != system { continue; }
        let Some(module) = module_row(ex, sde, candidate.carrier, candidate.module, candidate.owner).await? else { continue };
        if module != candidate.module { continue; }
        // Malformed positive effective data is a real fault, not a candidate
        // that silently falls through; a zero quantity makes the bay unusable.
        let Some((fuel_type, units)) = fuel::requirement(candidate.fuel_type, candidate.fuel_quantity)? else { continue };
        // Read exactly the stacks that were locked with the union; a newly
        // appeared cargo row is not in this set and can never be spent.
        let stacks = if candidate.fuel_stacks.is_empty() { Vec::new() }
            else { load_items(ex, sde, ItemQuery::Ids(&candidate.fuel_stacks)).await.map_err(db_err)? };
        if stacks.len() != candidate.fuel_stacks.len()
            || stacks.iter().any(|item| item.location_id != candidate.carrier || item.owner_id != candidate.owner
                || !candidates.fuel_hold_order.contains(&item.flag_id)) {
            return Err(db_err(infinity_storage::Error::StaleSnapshot("recloner fuel stack changed")));
        }
        let ids: Vec<_> = stacks.iter().filter(|item| item.type_id == fuel_type && !item.singleton && item.quantity > 0).map(|item| item.item_id).collect();
        let reserved = infinity_storage::dao::items::reservations::reserved(ex, &ids).await.map_err(db_err)?;
        let changes = match fuel::plan(&[(fuel_type, units)], &stacks, &reserved, sde, candidate.owner, HoldOrder::Explicit(&candidates.fuel_hold_order)) {
            Ok(changes) => changes,
            Err(_) => continue,
        };
        // The final seal admits exactly this attempt after the unified locks,
        // the durable identity revalidation and the complete fuel plan. A veto
        // that landed meanwhile spends nothing and moves to the next candidate.
        if !decision.seal() { continue; }
        let audience = match audience {
            Some(audience) => Some(audience.resolve(ex, sde).await?),
            None => None,
        };
        let protection_until = now.checked_add(RECLONER_ARRIVAL_PROTECTION).ok_or_else(|| CallError::Internal(anyhow::anyhow!("recloner protection deadline overflow")))?;
        return Ok(Some(Prepared {
            landing: crate::services::ship::loss::medical::ReclonerLanding {
                carrier: candidate.carrier, system, constellation, region, position: candidate.position,
                arrival_at: now, protection_until,
            },
            owner: candidate.owner, items: stacks, changes, audience,
        }));
    }
    Ok(None)
}

impl Prepared {
    /// Apply the Fleet rebirth inside the caller's loss transaction: spend the
    /// planned fuel, create the positioned capsule, set the medical
    /// destination with no station and record the recloner arrival before the
    /// shared body-loss finish.
    pub(in crate::services) async fn rebirth<E: From<OnlineChanged> + Send>(
        &self, ex: &(impl infinity_social::skills::runtime::SkillExecutor + ?Sized), outbox: &mut Outbox<E>, sde: &Arc<Sde>, fences: &OnlineFences,
        identity: &Identity, now: i64, loss: infinity_social::skills::body_change::BodyLoss,
    ) -> Result<(i64, infinity_social::skills::body_change::BodyRefresh), CallError> {
        let expected_ship = identity.ship_id.ok_or_else(|| CallError::Internal(anyhow::anyhow!("lost capsule identity missing")))?;
        let expected_system = identity.system_id.ok_or_else(|| CallError::Internal(anyhow::anyhow!("lost capsule system missing")))?;
        let system = self.landing.system;
        let mut fuel_outbox = Outbox::default();
        fuel::spend(ex, sde, &mut fuel_outbox, &self.items, &self.changes,
            || notify_error(infinity_core::messages::effects::INSUFFICIENT_FUEL)).await?;
        outbox.append_routed(fuel_outbox, |notification|
            crate::services::inventory::notifications::route_target(notification, self.owner, Some(identity.char_id)));
        if let Some(audience) = &self.audience {
            for item in &self.items {
                let Some(change) = self.changes.get(&item.item_id) else { continue };
                let mut updated = item.clone();
                match change.quantity {
                    Some(quantity) => updated.quantity = quantity,
                    None => updated.location_id = infinity_core::consts::LOCATION_JUNKYARD,
                }
                audience.item_change(outbox, item, &updated,
                    vec![(infinity_core::consts::IX_STACK_SIZE, marshal::Value::Int(item.quantity))], self.owner);
            }
        }
        let capsule = creation::positioned(ex, TYPE_CAPSULE, identity.char_id, system, self.landing.position).await.map_err(db_err)?;
        ship_assembly::begin_new(ex, &[capsule]).await.map_err(db_err)?;
        if !character_dao::set_medical_destination(ex, identity.char_id, expected_ship, identity.station_id, expected_system,
            capsule, None, system, self.landing.constellation, self.landing.region).await.map_err(db_err)? {
            return Err(CallError::Internal(anyhow::anyhow!("recloner relocation refused")));
        }
        clones::record_arrival(ex, &ArrivalRow {
            character_id: identity.char_id, capsule_id: capsule, source_capsule_id: expected_ship,
            kind: ArrivalKind::Recloner { protection_until: self.landing.protection_until, consumed: false, action: None },
            carrier_ship_id: self.landing.carrier, solar_system_id: system,
            x: self.landing.position[0], y: self.landing.position[1], z: self.landing.position[2],
            created_at: self.landing.arrival_at,
        }).await.map_err(db_err)?;
        let refresh = infinity_social::skills::body_change::finish_loss_tx(ex, outbox, sde, fences, identity.char_id, now, loss).await?;
        Ok((capsule, refresh))
    }
}

/// The durable carrier still owned, in the same system, assembled and piloted
/// by the candidate's live pilot.
async fn live_carrier(ex: &(impl Executor + ?Sized), sde: &Sde, candidate: &ReclonerCandidate, system: i64) -> Result<Option<Item>, CallError> {
    let Some(carrier) = load_items(ex, sde, ItemQuery::Id(candidate.carrier)).await.map_err(db_err)?.into_iter().next() else { return Ok(None) };
    if carrier.owner_id <= 0 || carrier.location_id != system || !carrier.singleton || carrier.owner_id != candidate.pilot { return Ok(None); }
    let Some(space) = selection::space_ship(ex, candidate.pilot).await.map_err(db_err)? else { return Ok(None) };
    if space.item_id != carrier.item_id { return Ok(None); }
    let Some(hull) = sde.types.get(carrier.type_id) else { return Ok(None) };
    if hull.category_id != Some(infinity_core::consts::CATEGORY_SHIP) { return Ok(None); }
    Ok(Some(carrier))
}

/// Revalidate the discovered candidate's carrier and owner under the locks.
async fn live_carrier_owned(ex: &(impl Executor + ?Sized), sde: &Sde, candidate: &Candidate) -> Result<Option<Item>, CallError> {
    let Some(carrier) = load_items(ex, sde, ItemQuery::Id(candidate.carrier)).await.map_err(db_err)?.into_iter().next() else { return Ok(None) };
    if carrier.owner_id != candidate.owner || !carrier.singleton { return Ok(None); }
    let Some(space) = selection::space_ship(ex, candidate.pilot).await.map_err(db_err)? else { return Ok(None) };
    if space.item_id != carrier.item_id { return Ok(None); }
    Ok(Some(carrier))
}

/// The module item still fitted on the carrier; returns its item id.
async fn module_row(ex: &(impl Executor + ?Sized), sde: &Sde, carrier: i64, module: i64, owner: i64) -> Result<Option<i64>, CallError> {
    let Some(row) = load_items(ex, sde, ItemQuery::Id(module)).await.map_err(db_err)?.into_iter().next() else { return Ok(None) };
    if row.location_id != carrier || row.owner_id != owner || !row.singleton
        || !infinity_service::inventory::is_fitting_flag(row.flag_id)
        || !sde.types.effects(row.type_id).iter().any(|effect| effect.effect_id == infinity_core::consts::dogma::EFFECT_CLONE_RESPAWN_BAY) {
        return Ok(None);
    }
    Ok(Some(row.item_id))
}

