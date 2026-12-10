//! `OnItemChange` delivery for `eve/client/script/environment/invCache.py`.
//! Corporate recipients use custody and role records; shared-bay audiences combine
//! sampled nearby pilots with fresh owner-bound configuration and affiliations.
//! Subscribers and durable notifications are not tracked here.
//! Market item changes use the same current custody-aware corporate audience; pushes
//! follow commit and are not a durable notification log. Change quantities are
//! projected to the client display limit; stored quantities stay exact.

use infinity_core::consts::{IX_LOCATION_ID, LOCATION_JUNKYARD};
use infinity_storage::dao::items::loading::Item;
use crate::db::outbox::Outbox;
use infinity_storage::Executor;
use infinity_sde::Sde;
use infinity_service::{call::{db_err, CallError}, items::item_change_dict};
use marshal::Value;
use std::collections::{HashMap, HashSet};
use super::reachability::Endpoint;
use infinity_storage::dao::items::deliveries::Ancestor;
use crate::db::Db;
use infinity_service::identity::Identity;
use crate::space::World;

/// Pretransaction lineage and compact visible, in-range pilot samples.
#[derive(Clone)]
pub(in crate::services) struct Audience {
    endpoints: Vec<(Endpoint, Vec<Ancestor>)>,
    candidates: HashMap<i64, Vec<(i64, i64, f64)>>,
    system: Option<i64>,
}

/// Per-endpoint recipients resolved against fresh owner-bound bay policy.
pub(in crate::services) struct ResolvedAudience {
    viewers: HashMap<(i64, i32), HashSet<i64>>,
}

impl Audience {
    pub(in crate::services) async fn capture(
        _identity: &Identity, db: &Db, world: &World, system: Option<i64>, endpoints: &[Endpoint],
    ) -> Result<Self, CallError> {
        let mut rows = Vec::with_capacity(endpoints.len());
        let mut roots = HashMap::<i64, (i32, i64, Vec<i32>)>::new();
        let mut lineages = HashMap::<i64, Vec<Ancestor>>::new();
        let mut seen = HashSet::new();
        for &endpoint in endpoints {
            if !seen.insert((endpoint.location, endpoint.flag)) { continue; }
            let ancestry = if let Some(rows) = lineages.get(&endpoint.location) { rows.clone() } else {
                let rows = infinity_storage::dao::items::deliveries::ancestry(db, endpoint.location).await.map_err(db_err)?;
                lineages.insert(endpoint.location, rows.clone());
                rows
            };
            let site_root = ancestry.iter().any(|row| Some(row.location_id) == system && super::site_containers::candidate(world.sde(), row.type_id));
            if !site_root && !super::movement::authority::shared_lineage(world.sde(), endpoint, ancestry.len(), |id| ancestry.iter().find(|row| row.item_id == id)) { continue; }
            if let Some(root) = ancestry.iter().find(|row| Some(row.location_id) == system) {
                let mut id = endpoint.location;
                let mut flag = endpoint.flag;
                for _ in 0..ancestry.len() {
                    let Some(row) = ancestry.iter().find(|row| row.item_id == id) else { break };
                    if id == root.item_id {
                        let flags = &mut roots.entry(id).or_insert_with(|| (row.type_id, row.owner_id, Vec::new())).2;
                        if !flags.contains(&flag) { flags.push(flag); }
                        break;
                    }
                    id = row.location_id;
                    flag = row.flag_id;
                }
            }
            rows.push((endpoint, ancestry));
        }
        let sde = world.sde().clone();
        let candidates = if let Some(system) = system.filter(|_| !roots.is_empty()) {
            world.with(system, move |space| {
                let mut candidates = HashMap::new();
                for (root, (type_id, owner, flags)) in roots {
                    let (Some(target), Some(target_pos)) = (space.ball(root), space.sample_position(root)) else { continue };
                    if !target.radius.is_finite() || target.radius < 0.0 || !target_pos.iter().all(|v| v.is_finite()) { continue; }
                    let mut viewers = Vec::new();
                    for pilot in space.pilots() {
                        let Some(character) = pilot.char_id else { continue };
                        if space.pilot_ball(character).is_none_or(|current| current.id != pilot.id) { continue; }
                        let Some(pos) = space.sample_position(pilot.id) else { continue };
                        let foreign_ship = character != owner && sde.types.get(type_id).is_some_and(|ty| ty.category_id == Some(infinity_core::consts::CATEGORY_SHIP));
                        if !pilot.radius.is_finite() || pilot.radius < 0.0 || !pos.iter().all(|v| v.is_finite())
                            || ((foreign_ship || super::site_containers::candidate(&sde, type_id)) && !space.visible_to(character, root)) { continue; }
                        let gap = crate::space::dist(pos, target_pos) - f64::from(pilot.radius) - f64::from(target.radius);
                        if gap.is_finite() && flags.iter().any(|flag|
                            super::reachability::root_in_range(&sde, type_id, *flag, pilot.id == root, Some(gap))) {
                            viewers.push((character, pilot.id, gap));
                        }
                    }
                    candidates.insert(root, viewers);
                }
                candidates
            }).await.unwrap_or_default()
        } else { HashMap::new() };
        Ok(Self { endpoints: rows, candidates, system })
    }

    pub(in crate::services) async fn resolve(
        &self, ex: &(impl Executor + ?Sized), sde: &Sde,
    ) -> Result<ResolvedAudience, CallError> {
        let mut hulls = HashMap::new();
        let mut people = HashSet::new();
        let mut checked = HashSet::new();
        for (endpoint, captured) in &self.endpoints {
            if checked.insert(endpoint.location) && infinity_storage::dao::items::deliveries::ancestry(ex, endpoint.location).await.map_err(db_err)? != *captured {
                return Err(infinity_service::call::notify_error(infinity_core::messages::ITEM_NOT_AT_ORIGINAL_LOCATION));
            }
            for row in captured {
                if sde.types.get(row.type_id).is_some_and(|ty| ty.category_id == Some(infinity_core::consts::CATEGORY_SHIP)) {
                    hulls.entry(row.item_id).or_insert(row.owner_id);
                    people.insert(row.owner_id);
                }
            }
        }
        if self.endpoints.is_empty() { return Ok(ResolvedAudience { viewers: HashMap::new() }); }
        for viewers in self.candidates.values() { people.extend(viewers.iter().map(|&(character, _, _)| character)); }
        let people: Vec<_> = people.into_iter().collect();
        let orgs = infinity_storage::dao::characters::members::organizations(ex, &people).await.map_err(db_err)?;
        let mut settings = HashMap::new();
        for &ship in hulls.keys() {
            settings.insert(ship, infinity_storage::dao::items::ship_configuration::get(ex, ship).await.map_err(db_err)?);
        }
        let mut viewers = HashMap::new();
        let mut site_ids: Vec<_> = self.endpoints.iter().flat_map(|(_, rows)| rows.iter())
            .filter(|row| super::site_containers::candidate(sde, row.type_id)).map(|row| row.item_id).collect();
        site_ids.sort_unstable();
        site_ids.dedup();
        let opened = super::site_containers::opened(ex, &site_ids, self.system).await?;
        let mut grants = HashMap::new();
        for (endpoint, rows) in &self.endpoints {
            let Some(root) = rows.iter().find(|row| Some(row.location_id) == self.system) else { continue };
            let Some(candidates) = self.candidates.get(&root.item_id) else { continue };
            let mut allowed = HashSet::new();
            for &(character, pilot_ship, gap) in candidates {
                let mut location = endpoint.location;
                let mut flag = endpoint.flag;
                let mut valid = false;
                let mut saw_ship = false;
                for _ in 0..rows.len() {
                    let Some(row) = rows.iter().find(|row| row.item_id == location) else { break };
                    let Some(ty) = sde.types.get(row.type_id) else { break };
                    let is_ship = ty.category_id == Some(infinity_core::consts::CATEGORY_SHIP);
                    let site = super::site_containers::candidate(sde, row.type_id);
                    let is_container = site || ty.group_id.is_some_and(|group| group == infinity_core::consts::GROUP_WRECK || infinity_core::consts::CARGO_CONTAINER_GROUPS.contains(&group));
                    if site && (!opened.contains(&row.item_id) || row.item_id != root.item_id) { break; }
                    if !row.singleton || (is_ship && row.quantity != 1) || (!is_ship && !is_container) { break; }
                    if is_ship {
                        saw_ship = true;
                        let permission = *grants.entry((character, row.item_id, row.owner_id)).or_insert_with(|| {
                            let corp = orgs.get(&character).copied().filter(|id| *id > 0);
                            let affiliation = super::bay_access::Affiliation {
                                fleet: character != row.owner_id && crate::services::fleets::same_fleet(character, row.owner_id),
                                corporation: corp.is_some() && corp == orgs.get(&row.owner_id).copied(),
                            };
                            super::bay_access::permissions_from(character, row.owner_id,
                                settings.get(&row.item_id).and_then(Option::as_ref), affiliation)
                        });
                        if !permission.allows(flag) { break; }
                    }
                    if row.item_id == root.item_id {
                        valid = (saw_ship || site) && super::reachability::root_in_range(sde, row.type_id, flag, pilot_ship == row.item_id, Some(gap));
                        break;
                    }
                    location = row.location_id;
                    flag = row.flag_id;
                }
                if valid { allowed.insert(character); }
            }
            viewers.insert((endpoint.location, endpoint.flag), allowed);
        }
        Ok(ResolvedAudience { viewers })
    }
}

impl ResolvedAudience {
    /// The movement core already queues the actor's direct change. Other viewers
    /// receive the destination row or a source-only junkyard removal. A previous
    /// owner may receive the updated quantity of their unchanged source row.
    pub(in crate::services) fn item_change<X: Send>(
        &self, outbox: &mut Outbox<X>, old: &Item, new: &Item, change: Vec<(i64, Value)>, actor: i64,
    ) {
        let source = self.viewers.get(&(old.location_id, old.flag_id));
        let destination = self.viewers.get(&(new.location_id, new.flag_id));
        let mut recipients = HashSet::new();
        if let Some(source) = source { recipients.extend(source.iter().copied()); }
        if let Some(destination) = destination { recipients.extend(destination.iter().copied()); }
        if old.location_id != LOCATION_JUNKYARD && old.owner_id != actor { recipients.insert(old.owner_id); }
        let same_owned_row = old.item_id == new.item_id && old.owner_id == new.owner_id
            && old.location_id == new.location_id && old.flag_id == new.flag_id
            && old.type_id == new.type_id && old.singleton == new.singleton
            && old.custom_info == new.custom_info;
        for character in recipients {
            if character == actor { continue; }
            if destination.is_some_and(|viewers| viewers.contains(&character))
                || (character == old.owner_id && same_owned_row) {
                let change = item_change_dict(change.iter().cloned());
                outbox.notify_pilot(character, "OnItemChange", vec![infinity_service::items::item_row(&new), change, Value::None]);
            } else {
                let gone = Item { location_id: LOCATION_JUNKYARD, ..old.clone() };
                let change = Value::Dict(vec![(Value::Int(IX_LOCATION_ID), Value::Int(old.location_id))]);
                outbox.notify_pilot(character, "OnItemChange", vec![infinity_service::items::item_row(&gone), change, Value::None]);
            }
        }
    }
}

/// Route a direct notification to the target when the caller is another pilot.
pub(in crate::services) fn route_target(notification: crate::db::outbox::Notification, target: i64, current: Option<i64>) -> crate::db::outbox::Notification {
    use crate::db::outbox::Notification;
    match notification {
        Notification::DirectClient { event, args } if current != Some(target) => Notification::Pilot { char_id: target, event, args },
        notification => notification,
    }
}
/// Deliver a clientless inventory operation's direct notices to its acting pilot.
pub(in crate::services) fn dispatch_pilot<T>(value: T, outbox: Outbox, world: &World, pilot: i64) -> Result<T, CallError> {
    let mut routed = Outbox::default();
    routed.append_routed(outbox, |notice| route_target(notice, pilot, None));
    crate::db::outbox::dispatch_world(value, routed, world)
}



