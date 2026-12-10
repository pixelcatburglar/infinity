//! Physical inventory reachability for eve/client/script/environment/invControllers.py station, ship-bay and
//! celestial-container inventories. Ancestry comes from `game.items`, type data
//! from the SDE, and sampled distances from the system actor. Shared ship bays
//! use the current owner-bound policy; POS tower-control inventories are not implemented.
//! Every secure ancestor revalidates its credential revision and session grant.

use infinity_core::consts::{CARGO_CONTAINER_GROUPS, CATEGORY_SHIP, GROUP_WRECK, FLAG_SHIP_HANGAR, FLAG_FLEET_HANGAR, MAX_CARGO_CONTAINER_TRANSFER_DISTANCE};
use infinity_core::consts::dogma::{ATTR_SHIP_MAINTENANCE_BAY_CAPACITY, ATTR_FLEET_HANGAR_CAPACITY};
use infinity_core::messages;
use infinity_storage::Executor;
use infinity_core::time::filetime_now;
use infinity_sde::Sde;
use infinity_service::call::{db_err, notify_error, CallError};
use crate::db::Db;
use infinity_service::identity::Identity;
use crate::space::World;
use std::collections::HashMap;
use std::sync::Arc;

/// dogma/const.py attributeMaxOperationalDistance.
const ATTR_MAX_OPERATIONAL_DISTANCE: i32 = 715;

#[derive(Clone, Copy)]
pub(in crate::services) struct Endpoint { pub location: i64, pub flag: i32 }

#[derive(Clone)]
pub(in crate::services) struct Reachability {
    character: Option<i64>, station: Option<i64>, ship: Option<i64>,
    system: Option<i64>, corporation: Option<i64>, capture: Arc<Capture>,
    session: Option<i64>, passwords: bool,
}

#[derive(Clone, Copy)]
struct Sample { gap: f64, visible: bool }

#[derive(Clone, Copy)]
pub(in crate::services) struct CanObserved { deployment: i64, epoch: i64, owner: i64, expires: i64, owned: bool, membership: u64 }

fn sample_can(s: &crate::space::System, id: i64) -> Option<CanObserved> {
    let ball = s.ball(id)?;
    let deployment = s.deployable(id)?;
    Some(CanObserved { deployment: deployment.deployment_id, epoch: deployment.epoch,
        owner: ball.owner_id, expires: deployment.current.expires_at,
        owned: deployment.lifecycle_owned() || !matches!(deployment.current.phase, crate::services::ship::deployables::PHASE_ACTIVE | "unanchored" | "anchored"),
        membership: s.combat_membership_generation(id)? })
}

pub(in crate::services) fn publish_can_empty(s: &mut crate::space::System, id: i64, expected: CanObserved, empty: bool) {
    if sample_can(s, id).is_some_and(|now| now.deployment == expected.deployment && now.epoch == expected.epoch
        && now.owner == expected.owner && now.membership == expected.membership && !now.owned
        && now.expires > filetime_now()) {
        s.publish_is_empty(id, empty);
    }
}

struct Capture {
    gaps: HashMap<i64, Sample>,
    /// Mobile Homes roots sampled in the same actor turn as `gaps`, keyed by
    /// the depot's own item id and covering endpoint roots and mid-lineage
    /// ancestors alike.
    depots: HashMap<i64, super::deployable_access::DepotObserved>,
    cans: HashMap<i64, CanObserved>,
    /// The actor turn's own clock from the last `refresh_depots`; `None` means
    /// the depots below are capture-time facts, never judged a second time.
    depot_clock: Option<i64>,
    ancestry: HashMap<i64, Vec<infinity_storage::dao::items::deliveries::LineageRow>>,
}
/// Evidence that the economy guard excludes a resident owner for one system.
pub(crate) struct ColdScope<'a> {
    world: &'a World,
    system: i64,
    _market: &'a infinity_economy::market::economy_lock::Guard,
}

impl<'a> ColdScope<'a> {
    pub(crate) fn new(world: &'a World, system: i64, market: &'a infinity_economy::market::economy_lock::Guard) -> Result<Self, CallError> {
        world.require_cold_system(system).map_err(CallError::Internal)?;
        Ok(Self { world, system, _market: market })
    }
    pub(crate) fn world(&self) -> &World { self.world }
    pub(crate) fn system(&self) -> i64 { self.system }
}

/// Borrowed authority retained by the cold executor throughout its transaction.
pub(in crate::services) struct ColdOwnEndpoint<'a> {
    _scope: &'a ColdScope<'a>,
    capture: ColdOwnCapture,
}

/// Immutable transaction inputs, valid only while the endpoint remains borrowed.
#[derive(Clone)]
pub(in crate::services) struct ColdOwnCapture {
    identity: Identity,
    ancestry: HashMap<i64, Vec<infinity_storage::dao::items::deliveries::LineageRow>>,
    flag: i32,
}

impl<'a> ColdOwnEndpoint<'a> {
    pub(in crate::services) async fn capture(scope: &'a ColdScope<'a>, db: &Db, identity: Identity) -> Result<Self, CallError> {
        let refused = || notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION);
        let ship = identity.ship_id.ok_or_else(refused)?;
        let current = infinity_storage::dao::characters::ship::current(db, identity.char_id).await.map_err(db_err)?.ok_or_else(refused)?;
        if identity.char_id <= 0 || identity.station_id.is_some() || identity.system_id != Some(scope.system)
            || current.station.is_some() || current.system != Some(scope.system) || current.ship != Some(ship)
            || current.corporation != identity.corp_id { return Err(refused()); }
        let rows = infinity_storage::dao::items::deliveries::ancestry_many(db, &[ship]).await.map_err(db_err)?;
        let mut ancestry = HashMap::new();
        ancestry.insert(ship, rows);
        Ok(Self { _scope: scope, capture: ColdOwnCapture { identity, ancestry, flag: infinity_core::consts::FLAG_CARGO } })
    }
    pub(in crate::services) fn capture_data(&self) -> ColdOwnCapture { self.capture.clone() }
    pub(in crate::services) fn set_flag(&mut self, flag: i32) { self.capture.flag = flag; }
}

impl ColdOwnCapture {
    pub(in crate::services) fn identity(&self) -> Identity { self.identity }
    pub(in crate::services) async fn inspect(&self, ex: &(impl Executor + ?Sized), sde: &Sde) -> Result<CheckedEndpoints, CallError> {
        let ship = self.identity.ship_id.ok_or_else(|| notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION))?;
        Inspector {
            character: Some(self.identity.char_id), station: None, ship: Some(ship),
            system: self.identity.system_id, corporation: Some(self.identity.corp_id),
            session: None, passwords: true,
            ancestry: &self.ancestry, physical: Physical::ColdOwn,
        }.inspect_many(ex, sde, &[Endpoint { location: ship, flag: self.flag }], None).await
    }
}

enum Physical<'a> { Live(&'a HashMap<i64, Sample>, &'a HashMap<i64, super::deployable_access::DepotObserved>, &'a HashMap<i64, CanObserved>, Option<i64>), ColdOwn }
struct Inspector<'a> {
    character: Option<i64>, station: Option<i64>, ship: Option<i64>,
    system: Option<i64>, corporation: Option<i64>,
    session: Option<i64>, passwords: bool,
    ancestry: &'a HashMap<i64, Vec<infinity_storage::dao::items::deliveries::LineageRow>>,
    physical: Physical<'a>,
}


/// Fresh lineages and admission decisions for a single batch; a lineage alone is not an access grant.
pub(in crate::services) struct CheckedEndpoints {
    pub admitted: Vec<bool>,
    depots: HashMap<i64, super::deployable_access::DepotObserved>,
    /// The actor-turn clock of `depots`: the refresh turn's own time, or
    /// `None` for a capture whose depot facts were never refreshed.
    depot_clock: Option<i64>,
    lineages: HashMap<i64, (bool, HashMap<i64, infinity_storage::dao::items::deliveries::Ancestor>)>,
    full_lineages: HashMap<i64, Vec<infinity_storage::dao::items::deliveries::LineageRow>>,
    debris: HashMap<i64, infinity_storage::dao::items::persistent_debris::DebrisMeta>,
}

impl CheckedEndpoints {
    /// The admitted Mobile Homes root above `location`, found through this
    /// endpoint's own captured lineage: a box inside a depot resolves to the
    /// depot. Write gates apply the caller's real capability to this root.
    pub(in crate::services) fn depot_root(&self, location: i64) -> Option<super::deployable_access::DepotObserved> {
        self.full_lineages.get(&location)?.iter()
            .find_map(|row| self.depots.get(&row.ancestor.item_id).copied())
    }
    /// The clock this check's depot facts were judged at: the refresh turn's
    /// own time, or now for a capture that was never refreshed, so a write
    /// gate and the fresh turn share one judgment, never a second wall clock.
    pub(in crate::services) fn depot_clock(&self) -> i64 {
        self.depot_clock.unwrap_or_else(infinity_core::time::filetime_now)
    }
    pub(in crate::services) fn lineage(&self, location: i64) -> Option<&HashMap<i64, infinity_storage::dao::items::deliveries::Ancestor>> {
        self.lineages.get(&location).and_then(|(valid, rows)| valid.then_some(rows))
    }
    pub(in crate::services) fn full_lineage(&self, location: i64) -> Option<&[infinity_storage::dao::items::deliveries::LineageRow]> {
        self.lineages.get(&location).filter(|(valid, _)| *valid)?;
        self.full_lineages.get(&location).map(Vec::as_slice)
    }
    pub(in crate::services) fn loss_root(&self, location: i64) -> Result<Option<i64>, CallError> {
        let mut roots = self.lineage(location).into_iter().flat_map(|rows| rows.keys())
            .filter(|id| self.debris.contains_key(*id));
        let root = roots.next().copied();
        if roots.next().is_some() { return Err(notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION)); }
        Ok(root)
    }
    pub(in crate::services) fn loss_expired(&self, location: i64) -> bool {
        self.lineage(location).is_some_and(|rows| rows.keys().any(|id|
            self.debris.get(id).is_some_and(|meta| meta.expires_at <= filetime_now())))
    }
}

fn in_range(gap: Option<f64>, operational_distance: Option<f64>) -> bool {
    let limit = operational_distance.unwrap_or(MAX_CARGO_CONTAINER_TRANSFER_DISTANCE);
    limit.is_finite() && gap.is_some_and(|gap| gap.is_finite() && gap <= limit)
}

/// Evaluate an already-sampled physical root; visibility and ancestry remain caller responsibilities.
pub(crate) fn root_in_range(sde: &Sde, type_id: i32, flag: i32, active_ship: bool, gap: Option<f64>) -> bool {
    let Some(ty) = sde.types.get(type_id) else { return false };
    if super::site_containers::candidate(sde, type_id) && !matches!(flag, 0 | infinity_core::consts::FLAG_CARGO) { return false; }
    if ty.category_id == Some(CATEGORY_SHIP) {
        if active_ship { return gap.is_some(); }
        let attribute = match flag {
            FLAG_SHIP_HANGAR => ATTR_SHIP_MAINTENANCE_BAY_CAPACITY,
            FLAG_FLEET_HANGAR => ATTR_FLEET_HANGAR_CAPACITY,
            _ => return false,
        };
        if !ty.attribute(attribute).is_some_and(|capacity| capacity.is_finite() && capacity > 0.0) { return false; }
        in_range(gap, Some(MAX_CARGO_CONTAINER_TRANSFER_DISTANCE))
    } else if super::site_containers::candidate(sde, type_id) || ty.group_id.is_some_and(|g| g == GROUP_WRECK || CARGO_CONTAINER_GROUPS.contains(&g)) {
        in_range(gap, ty.attribute(ATTR_MAX_OPERATIONAL_DISTANCE))
    } else { false }
}

impl Reachability {
    pub(in crate::services) async fn capture(identity: &Identity, db: &Db, world: &World, space_system: Option<i64>, endpoints: &[Endpoint]) -> Result<Self, CallError> {
        let character = (identity.char_id != 0).then_some(identity.char_id);
        let station = identity.station_id;
        let ship = identity.ship_id;
        let system = space_system;
        let corporation = (identity.corp_id != 0).then_some(identity.corp_id);
        let mut candidates = HashMap::new();
        let mut ancestry = HashMap::new();
        let mut ids: Vec<_> = endpoints.iter().map(|endpoint| endpoint.location).collect();
        ids.sort_unstable();
        ids.dedup();
        for &id in &ids {
            candidates.insert(id, false);
            ancestry.insert(id, Vec::new());
        }
        if !ids.is_empty() {
            for row in infinity_storage::dao::items::deliveries::ancestry_many(db, &ids).await.map_err(db_err)? {
                candidates.insert(row.ancestor.item_id, character != Some(row.ancestor.owner_id) || super::site_containers::candidate(world.sde(), row.ancestor.type_id));
                ancestry.get_mut(&row.origin).expect("seeded lineage").push(row);
            }
        }
        let mut gaps = HashMap::new();
        let mut depots = HashMap::new();
        let mut cans = HashMap::new();
        if station.is_none() {
            if let (Some(system), Some(ship), Some(character)) = (system, ship, character) {
                let sampled = world.with(system, move |s| {
                    let mut gaps = HashMap::new();
                    let mut depots = HashMap::new();
                    let mut cans = HashMap::new();
                    if s.pilot_ball(character).is_none_or(|pilot| pilot.id != ship) { return (gaps, depots, cans); }
                    let (Some(pilot), Some(pilot_pos)) = (s.ball(ship), s.sample_position(ship)) else { return (gaps, depots, cans) };
                    if !pilot.radius.is_finite() || pilot.radius < 0.0 || !pilot_pos.iter().all(|v| v.is_finite()) { return (gaps, depots, cans); }
                    for (id, foreign) in candidates {
                        if let Some(observed) = super::deployable_access::sample(s, id, pilot_pos, f64::from(pilot.radius)) {
                            depots.insert(id, observed);
                        }
                        if let Some(observed) = sample_can(s, id) { cans.insert(id, observed); }
                        let (Some(root), Some(root_pos)) = (s.ball(id), s.sample_position(id)) else { continue };
                        if !root.radius.is_finite() || root.radius < 0.0 || !root_pos.iter().all(|v| v.is_finite()) { continue; }
                        let gap = crate::space::dist(pilot_pos, root_pos) - f64::from(pilot.radius) - f64::from(root.radius);
                        if gap.is_finite() {
                            gaps.insert(id, Sample { gap, visible: !foreign || s.visible_to(character, id) });
                        }
                    }
                    (gaps, depots, cans)
                }).await.unwrap_or_default();
                (gaps, depots, cans) = sampled;
            }
        }
        let session = world.online_session(identity.char_id).map(|session| session.session_id);
        Ok(Self { character, station, ship, system, corporation, session, passwords: true, capture: Arc::new(Capture { gaps, depots, cans, depot_clock: None, ancestry }) })
    }

    /// Physical hulls in the existing endpoint ancestry, not an access grant.
    pub(in crate::services) fn ship_ids<'a>(&'a self, sde: &'a Sde) -> impl Iterator<Item = i64> + 'a {
        self.capture.ancestry.values().flatten()
            .filter(|row| sde.types.get(row.ancestor.type_id).is_some_and(|ty| ty.category_id == Some(CATEGORY_SHIP)))
            .map(|row| row.ancestor.item_id)
    }

    /// Only the password handshake may inspect physical reach without already
    /// having the credential it is about to verify.
    pub(super) fn password_endpoint(&mut self) { self.passwords = false; }

    pub(in crate::services) async fn check(&self, ex: &(impl Executor + ?Sized), sde: &Sde, endpoint: Endpoint) -> Result<(), CallError> {
        if self.inspect_many(ex, sde, &[endpoint]).await?.admitted[0] { Ok(()) }
        else { Err(notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION)) }
    }

    pub(in crate::services) async fn check_many(&self, ex: &(impl Executor + ?Sized), sde: &Sde, endpoints: &[Endpoint]) -> Result<Vec<bool>, CallError> {
        Ok(self.inspect_many(ex, sde, endpoints).await?.admitted)
    }

    pub(in crate::services) async fn inspect_many(&self, ex: &(impl Executor + ?Sized), sde: &Sde, endpoints: &[Endpoint]) -> Result<CheckedEndpoints, CallError> {
        Inspector {
            character: self.character, station: self.station, ship: self.ship,
            system: self.system, corporation: self.corporation,
            session: self.session, passwords: self.passwords,
            ancestry: &self.capture.ancestry, physical: Physical::Live(&self.capture.gaps, &self.capture.depots, &self.capture.cans, self.capture.depot_clock),
        }.inspect_many(ex, sde, endpoints, None).await
    }

    /// Source and read endpoints may traverse a ship retained inside a real
    /// loss-debris root; destination endpoints retain ordinary ship-bay ACLs.
    pub(in crate::services) async fn inspect_mixed(&self, ex: &(impl Executor + ?Sized), sde: &Sde,
        endpoints: &[Endpoint], sources: &[bool]) -> Result<CheckedEndpoints, CallError> {
        if endpoints.len() != sources.len() {
            return Err(CallError::Internal(anyhow::anyhow!("inventory endpoint use count mismatch")));
        }
        Inspector {
            character: self.character, station: self.station, ship: self.ship,
            system: self.system, corporation: self.corporation,
            session: self.session, passwords: self.passwords,
            ancestry: &self.capture.ancestry, physical: Physical::Live(&self.capture.gaps, &self.capture.depots, &self.capture.cans, self.capture.depot_clock),
        }.inspect_many(ex, sde, endpoints, Some(sources)).await
    }

    /// The sampled depot observation for `id`, when it is an admitted Mobile
    /// Homes root of this capture's endpoints or lineage. Mutation paths renew
    /// the accessed depot by this identity after commit.
    pub(in crate::services) fn depot(&self, id: i64) -> Option<super::deployable_access::DepotObserved> {
        self.capture.depots.get(&id).copied()
    }
    pub(in crate::services) fn depot_can(&self, id: i64) -> Option<CanObserved> { self.capture.cans.get(&id).copied() }
    /// The admitted Mobile Homes root above `location`, found through this
    /// endpoint's own captured lineage: nested containers inside a depot
    /// resolve to the depot, other locations to `None`.
    pub(in crate::services) fn depot_root(&self, location: i64) -> Option<super::deployable_access::DepotObserved> {
        self.capture.ancestry.get(&location)?.iter()
            .find_map(|row| self.depot(row.ancestor.item_id))
    }

    /// Refresh this capture's depot facts in one actor turn after every
    /// resource the caller's transaction consumes is held: each previously
    /// sampled depot root is re-sampled and must name the same deployment
    /// identity (`deployment_id`/`epoch`/`owner_id`) the durable rows and
    /// item locks bind. A replaced deployment refuses; it is never
    /// re-admitted under the same item id. Every `required` root's capability
    /// is judged at the turn's own clock, and `refit` additionally resolves
    /// the first admitted depot inside its own fitting range (a cloaked or
    /// warping ship has none). The refreshed facts and the turn's clock replace the stale ones
    /// in place for the transaction and every retry: one judgment, never a
    /// second sample. `None` means the refresh refused.
    pub(in crate::services) async fn refresh_depots(
        &mut self, world: &World,
        required: &[(i64, super::deployable_access::DepotCapability)], refit: bool,
    ) -> Option<Option<super::deployable_access::DepotObserved>> {
        // A caller that touches no depot adds no actor turn at all.
        if required.is_empty() && !refit && self.capture.cans.is_empty() { return Some(None); }
        let (Some(system), Some(ship), Some(character)) = (self.system, self.ship, self.character)
            else { return None };
        // `world.with` requires 'static closure data: the small id/capability
        // pairs and the sampled baseline move in owned; ancestry and gaps are
        // never copied.
        let previous = self.capture.depots.clone();
        let previous_cans = self.capture.cans.clone();
        let required: Vec<(i64, super::deployable_access::DepotCapability)> = required.to_vec();
        let refreshed = world.with(system, move |s| {
            let now = infinity_core::time::filetime_now();
            let (pilot_radius, pilot_pos) = super::deployable_access::pilot_measure(s, ship, character)?;
            let mut fresh = HashMap::with_capacity(previous.len());
            for (&id, old) in &previous {
                let observed = super::deployable_access::sample(s, id, pilot_pos, pilot_radius)?;
                if observed.deployment_id != old.deployment_id || observed.epoch != old.epoch
                    || observed.owner_id != old.owner_id { return None; }
                fresh.insert(id, observed);
            }
            let mut cans = HashMap::with_capacity(previous_cans.len());
            for (&id, old) in &previous_cans {
                let observed = sample_can(s, id)?;
                if observed.deployment != old.deployment || observed.epoch != old.epoch
                    || observed.owner != old.owner || observed.membership != old.membership || observed.owned || observed.expires <= now { return None; }
                cans.insert(id, observed);
            }
            for &(id, capability) in &required {
                let observed = fresh.get(&id)?;
                if !super::deployable_access::admit(observed, character, capability, now) { return None; }
            }
            let facility = if refit {
                let pilot = s.ball(ship)?;
                if pilot.cloak != 0 || pilot.mode == crate::space::MODE_WARP { return None; }
                Some(s.deployables_ids().iter().find_map(|&depot| {
                    let observed = super::deployable_access::sample(s, depot, pilot_pos, pilot_radius)?;
                    super::deployable_access::admit(&observed, character,
                        super::deployable_access::DepotCapability::Refit, now).then_some(observed)
                })?)
            } else { None };
            Some((fresh, cans, now, facility))
        }).await.flatten()?;
        let (fresh, cans, now, facility) = refreshed;
        // Every current caller refreshes before its transaction's first
        // clone of this capture, so the Arc is uniquely owned here; a shared
        // Arc is an invariant violation, not a refusal.
        let capture = Arc::get_mut(&mut self.capture).expect("refresh_depots runs before the capture is shared");
        capture.depots = fresh;
        capture.cans = cans;
        capture.depot_clock = Some(now);
        Some(facility)
    }
}

impl Inspector<'_> {
    async fn inspect_many(&self, ex: &(impl Executor + ?Sized), sde: &Sde, endpoints: &[Endpoint], sources: Option<&[bool]>) -> Result<CheckedEndpoints, CallError> {
        let mut lineages = HashMap::new();
        let mut full_lineages = HashMap::new();
        let mut hulls = std::collections::HashSet::new();
        let mut ids: Vec<_> = endpoints.iter().map(|endpoint| endpoint.location).collect();
        ids.sort_unstable();
        ids.dedup();
        let mut batches: HashMap<_, Vec<_>> = ids.iter().map(|&id| (id, Vec::new())).collect();
        if !ids.is_empty() {
            for row in infinity_storage::dao::items::deliveries::ancestry_many(ex, &ids).await.map_err(db_err)? {
                batches.get_mut(&row.origin).expect("seeded lineage").push(row);
            }
        }
        let mut offices = HashMap::new();
        for (id, rows) in batches {
            let valid = self.ancestry.get(&id) == Some(&rows);
            if valid {
                for row in &rows {
                    if self.passwords && super::secure::secure_type(sde, row.ancestor.type_id) {
                        super::secure::check_open(ex, sde, row.ancestor.item_id, row.ancestor.owner_id,
                            self.character.unwrap_or(0), self.session).await?;
                    }
                    if self.foreign_ship(sde, &row.ancestor) { hulls.insert((row.ancestor.item_id, row.ancestor.owner_id)); }
                    if let Some(office) = &row.office { offices.insert(row.ancestor.item_id, office.clone()); }
                }
            }
            if valid { full_lineages.insert(id, rows.clone()); }
            lineages.insert(id, (valid, rows.into_iter().map(|row| (row.ancestor.item_id, row.ancestor)).collect::<HashMap<_, _>>()));
        }
        let current_corporation = if offices.is_empty() {
            None
        } else {
            infinity_service::corporation::load(ex, self.character.unwrap_or(0)).await?
                .filter(|authority| authority.live && Some(authority.corporation) == self.corporation)
                .map(|authority| authority.corporation)
        };
        let hulls: Vec<_> = hulls.into_iter().collect();
        let mut ancestor_ids: Vec<_> = lineages.values()
            .flat_map(|(_, rows)| rows.keys().copied()).collect();
        ancestor_ids.sort_unstable();
        ancestor_ids.dedup();
        // Secure and surplus balances are domain custody, never ordinary cargo.
        if infinity_storage::dao::skyhooks::custody(ex, &ancestor_ids).await.map_err(db_err)?
            || infinity_storage::dao::mercenary_dens::custody(ex, &ancestor_ids).await.map_err(db_err)?
            || infinity_storage::dao::sov_upgrades::custody(ex, &ancestor_ids).await.map_err(db_err)? {
            return Ok(CheckedEndpoints { admitted: vec![false; endpoints.len()], depots: HashMap::new(),
                depot_clock: None, lineages, full_lineages, debris: HashMap::new() });
        }
        let debris = infinity_storage::dao::items::persistent_debris::by_roots(ex, &ancestor_ids).await.map_err(db_err)?;
        let permissions = super::bay_access::permissions_many(ex, self.character.unwrap_or(0), &hulls).await?;
        let (depots, depot_clock) = match &self.physical {
            Physical::Live(_, depots, _, clock) => ((*depots).clone(), *clock),
            Physical::ColdOwn => (HashMap::new(), None),
        };
        // Every lifecycle-owned root in this system, including the depot ejected
        // can, carries its own deadline and pending authority, never
        // the ordinary container arm: a due expiry or an outstanding
        // terminal is not a reachable container. Roots without a
        // `space_item_state` row keep the unchanged ordinary behavior.
        let states: HashMap<i64, _> = match &self.physical {
            Physical::Live(..) => {
                let ids: Vec<_> = lineages.values().flat_map(|(_, rows)| rows.keys().copied()).collect();
                infinity_storage::dao::items::space_items::by_items(ex, &ids).await.map_err(db_err)?
                    .into_iter().map(|row| (row.item_id, row)).collect()
            }
            Physical::ColdOwn => HashMap::new(),
        };
        let mut site_ids: Vec<_> = lineages.values().flat_map(|(_, rows)| rows.values())
            .filter(|row| super::site_containers::candidate(sde, row.type_id)).map(|row| row.item_id).collect();
        site_ids.sort_unstable();
        site_ids.dedup();
        let opened = super::site_containers::opened(ex, &site_ids, self.system).await?;
        let mut admitted = Vec::with_capacity(endpoints.len());
        let now = filetime_now();
        for (index, &endpoint) in endpoints.iter().enumerate() {
            let (valid, rows) = &lineages[&endpoint.location];
            let expired = rows.keys().any(|id| debris.get(id).is_some_and(|meta| meta.expires_at <= now));
            let source = sources.is_some_and(|flags| flags[index]);
            let site_allowed = rows.values().filter(|row| super::site_containers::candidate(sde, row.type_id))
                .all(|row| opened.contains(&row.item_id) && self.station.is_none()
                    && Some(row.location_id) == self.system && !sources.is_some_and(|flags| !flags[index]));
            admitted.push(if *valid && !expired && site_allowed { self.check_endpoint(sde, endpoint, rows, &offices, &permissions, current_corporation, &states, &debris, source) } else { false });
        }
        Ok(CheckedEndpoints { admitted, depots, depot_clock, lineages, full_lineages, debris })
    }

    fn foreign_ship(&self, sde: &Sde, row: &infinity_storage::dao::items::deliveries::Ancestor) -> bool {
        self.station.is_none() && self.character.is_some_and(|character| character != row.owner_id)
            && row.singleton && row.quantity == 1 && sde.types.get(row.type_id).is_some_and(|ty| ty.category_id == Some(CATEGORY_SHIP))
    }

    fn check_endpoint(&self, sde: &Sde, endpoint: Endpoint,
        rows: &HashMap<i64, infinity_storage::dao::items::deliveries::Ancestor>,
        offices: &HashMap<i64, infinity_storage::dao::items::deliveries::OfficeMetadata>,
        permissions: &HashMap<(i64, i64), super::bay_access::Permissions>, current_corporation: Option<i64>,
        states: &HashMap<i64, infinity_storage::dao::items::space_items::SpaceItem>,
        debris: &HashMap<i64, infinity_storage::dao::items::persistent_debris::DebrisMeta>, source: bool) -> bool {
        let mut id = endpoint.location;
        let mut flag = endpoint.flag;
        let now = match &self.physical {
            Physical::Live(_, _, _, clock) => clock.unwrap_or_else(filetime_now),
            Physical::ColdOwn => filetime_now(),
        };
        let mut roots = rows.values().filter(|row| debris.contains_key(&row.item_id) && Some(row.location_id) == self.system);
        let debris_root = roots.next().map(|row| row.item_id);
        if roots.next().is_some() { return false; }
        let in_debris = source && self.station.is_none() && debris_root.is_some();
        for _ in 0..=rows.len() {
            if self.station == Some(id) && sde.map.station(id).is_some() { return true; }
            if let Some(office) = offices.get(&id) {
                let (Some(station), Some(corp)) = (self.station, current_corporation) else { return false };
                // An inactive (impounded, released or expired) lease is still the
                // recognized custody but grants no ordinary reach.
                let active = office.is_active(filetime_now());
                return active && office.corporation_id == corp && office.station_id == station;
            }
            let Some(row) = rows.get(&id) else { return false };
            if let Some(state) = states.get(&id) {
                if crate::services::ship::space_items::container_kind(&state.kind) {
                    let Physical::Live(_, _, cans, _) = &self.physical else { return false };
                    if state.pending_terminal.is_some() || !(matches!(state.phase.as_str(), crate::services::ship::deployables::PHASE_ACTIVE | "unanchored" | "anchored")
                        || matches!(state.phase.as_str(), "anchoring" | "unanchoring") && state.phase_ready_at <= now)
                        || state.expires_at <= now || !cans.get(&id).is_some_and(|can|
                            can.deployment == state.deployment_id && can.epoch == state.terminal_epoch
                                && can.expires == state.expires_at && can.owner == row.owner_id && !can.owned && can.expires > now) { return false; }
                }
            }
            let Some(ty) = sde.types.get(row.type_id) else { return false };
            let is_ship = ty.category_id == Some(CATEGORY_SHIP);
            let site = super::site_containers::candidate(sde, row.type_id);
            let is_cargo = site || ty.group_id.is_some_and(|g| g == GROUP_WRECK || CARGO_CONTAINER_GROUPS.contains(&g));
            if sde.space_components.cargo_capacity(row.type_id).is_some() {
                // A published Mobile Homes root admits the shared read proof:
                // owner, in this system's actor, its own row carrying flag 0
                // and the sampled phase and surface gap in range. Write
                // capabilities are re-checked by the caller that owns them.
                if self.station.is_some() || !row.singleton || row.quantity != 1 || row.flag_id != 0
                    || self.system != Some(row.location_id) { return false; }
                let (Physical::Live(_, depots, _, clock), Some(character)) = (&self.physical, self.character) else { return false };
                return depots.get(&id).is_some_and(|observed|
                    super::deployable_access::admit(observed, character, super::deployable_access::DepotCapability::Read,
                        clock.unwrap_or_else(filetime_now)));
            }
            if (!is_ship && !is_cargo) || !row.singleton || (is_ship && row.quantity != 1) { return false; }
            if is_ship && in_debris
                && !matches!(flag, infinity_core::consts::FLAG_CARGO | FLAG_FLEET_HANGAR | FLAG_SHIP_HANGAR)
                && !infinity_service::inventory::is_fitting_flag(flag) { return false; }
            if is_ship && !in_debris {
                if self.station.is_some() && self.character != Some(row.owner_id) { return false; }
                let Some(character) = self.character else { return false };
                let key = (id, row.owner_id);
                let access = permissions.get(&key).copied().unwrap_or_else(||
                    super::bay_access::permissions_from(character, row.owner_id, None, Default::default()));
                if !access.allows(flag) { return false; }
            }
            if self.station.is_none() && self.system == Some(row.location_id) {
                return match &self.physical {
                    Physical::Live(gaps, _, _, _) => {
                        let sample = gaps.get(&id);
                        if (site || debris_root == Some(id) || is_ship && self.character != Some(row.owner_id))
                            && !sample.is_some_and(|sample| sample.visible) { return false; }
                        root_in_range(sde, row.type_id, flag, self.ship == Some(id), sample.map(|sample| sample.gap))
                    }
                    Physical::ColdOwn => is_ship && self.ship == Some(id) && endpoint.location == id
                        && flag == infinity_core::consts::FLAG_CARGO && row.flag_id == 0
                        && self.character == Some(row.owner_id),
                };
            }
            flag = row.flag_id;
            id = row.location_id;
        }
        false
    }
}

#[cfg(all(test, feature = "tests-inventory"))] mod tests;
