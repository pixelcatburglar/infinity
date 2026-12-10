//! Saved fleet topology from character settings, mirroring fleetSvc.StoreFleetSetup
//! and LoadSetup and evefleet/fleetSetupConst.py. Settings are persisted by charMgr;
//! the live fleet stays process-local. Occupied surplus wings and squads are retained
//! so loading a setup cannot invalidate an online or reconnecting member's seat.
use super::*;
use serde::Deserialize;
use std::collections::{BTreeMap, HashSet};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Setup {
    setup_name: String,
    wings_info: BTreeMap<String, SetupWing>,
    motd: Option<String>,
    is_free_move: Option<bool>,
    max_fleet_size: Option<usize>,
    default_squad: Option<(String, usize, String)>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SetupWing {
    wing_name: String,
    wing_idx: usize,
    squad_names: Vec<String>,
}

impl Setup {
    fn valid(&self, members: usize) -> bool {
        if self.setup_name.trim().is_empty() || self.wings_info.len() > MAX_WINGS
            || self.max_fleet_size.is_some_and(|n| n < members.max(1) || n > MAX_MEMBERS) {
            return false;
        }
        let mut names = HashSet::new();
        let mut indices = HashSet::new();
        for (key, w) in &self.wings_info {
            let name = w.wing_name.trim().to_lowercase();
            if name.is_empty() || key != &w.wing_name.to_lowercase()
                || w.wing_name.chars().count() > MAX_NAME_LENGTH || !names.insert(name)
                || w.wing_idx >= self.wings_info.len() || !indices.insert(w.wing_idx)
                || w.squad_names.len() > MAX_SQUADS
                || w.squad_names.iter().any(|s| s.chars().count() > MAX_NAME_LENGTH) {
                return false;
            }
        }
        if let Some((wing, index, name)) = &self.default_squad {
            if !self.wings_info.values().any(|w| w.wing_name == *wing && w.squad_names.get(*index) == Some(name)) {
                return false;
            }
        }
        true
    }
}

pub(in crate::services) fn valid_saved(raw: &[u8]) -> bool {
    let Ok(text) = std::str::from_utf8(raw) else { return false };
    let Ok(setups) = serde_yaml_ng::from_str::<Vec<Setup>>(text) else { return false };
    let mut names = HashSet::new();
    setups.iter().all(|s| s.valid(0) && names.insert(&s.setup_name))
}

pub(super) async fn load(c: &mut Client, call: &Call<'_>, fleet_id: i64, me: i64) -> CallResult {
    let invalid = || notify_error(messages::fleets::INVALID_REQUEST);
    let [name] = call.args else { return Err(invalid()) };
    let name = name.as_text().ok_or_else(invalid)?;
    {
        let st = state();
        let f = st.fleets.get(&fleet_id).ok_or_else(invalid)?;
        if !st.is_member(fleet_id, me) || !f.members.get(&me).is_some_and(|m| m.job & JOB_CREATOR != 0) {
            return Err(notify_error(messages::fleets::LEADER_REQUIRED));
        }
    }
    let raw = infinity_storage::dao::characters::settings::get(&c.db, me, "fleetSetups").await
        .map_err(|e| CallError::Internal(e.into()))?.ok_or_else(invalid)?;
    let text = std::str::from_utf8(&raw.value).map_err(|_| invalid())?;
    let setups: Vec<Setup> = serde_yaml_ng::from_str(text).map_err(|_| invalid())?;
    let mut matching = setups.into_iter().filter(|s| s.setup_name == name);
    let setup = matching.next().ok_or_else(invalid)?;
    if matching.next().is_some() { return Err(invalid()); }
    let mut st = state();
    let f = st.fleets.get_mut(&fleet_id).ok_or_else(invalid)?;
    // The database read yields: the caller must still own this live seat.
    if !f.members.get(&me).is_some_and(|m| m.job & JOB_CREATOR != 0 && m.reconnect.is_none() && m.active_session == Some(c.session.sid)) {
        return Err(notify_error(messages::fleets::LEADER_REQUIRED));
    }
    if !setup.valid(f.members.len()) { return Err(invalid()); }
    apply(&c.world, f, setup);
    Ok(Value::Bool(true))
}

fn apply(world: &World, f: &mut Fleet, setup: Setup) {
    // All fallible validation precedes ID allocation, mutation and publication.
    let old_options = options_value(&f.options);
    let mut events = Vec::new();
    f.wings.sort_unstable_by_key(|w| w.id);
    for w in &mut f.wings { w.squads.sort_unstable_by_key(|s| s.id); }
    let mut desired: Vec<_> = setup.wings_info.into_values().collect();
    desired.sort_unstable_by_key(|w| w.wing_idx);
    let desired_count = desired.len();
    for (index, wanted) in desired.into_iter().enumerate() {
        if index == f.wings.len() {
            let id = next_id();
            f.wings.push(Wing { id, name: String::new(), squads: Vec::new() });
            events.push(("OnFleetWingAdded", vec![Value::Int(id)]));
        }
        let wing = &mut f.wings[index];
        if wing.name != wanted.wing_name {
            wing.name = wanted.wing_name;
            events.push(("OnFleetWingNameChanged", vec![Value::Int(wing.id), Value::unicode(wing.name.as_str())]));
        }
        let count = wanted.squad_names.len();
        for (index, name) in wanted.squad_names.into_iter().enumerate() {
            if index == wing.squads.len() {
                let id = next_id();
                wing.squads.push(Squad { id, name: String::new() });
                events.push(("OnFleetSquadAdded", vec![Value::Int(wing.id), Value::Int(id)]));
            }
            let squad = &mut wing.squads[index];
            if squad.name != name {
                squad.name = name;
                events.push(("OnFleetSquadNameChanged", vec![Value::Int(squad.id), Value::unicode(squad.name.as_str())]));
            }
        }
        let mut index = wing.squads.len();
        while index > count {
            index -= 1;
            if !f.members.values().any(|m| m.squad == wing.squads[index].id) {
                let squad = wing.squads.remove(index);
                events.push(("OnFleetSquadDeleted", vec![Value::Int(squad.id)]));
            }
        }
    }
    let mut index = f.wings.len();
    while index > desired_count {
        index -= 1;
        if !f.members.values().any(|m| m.wing == f.wings[index].id) {
            let wing = f.wings.remove(index);
            events.push(("OnFleetWingDeleted", vec![Value::Int(wing.id)]));
        }
    }
    // Outstanding invitations cannot retain a seat deleted by the setup.
    f.invites.retain(|_, (wing, squad, role)| match *role {
        ROLE_LEADER => true,
        ROLE_WING_COMMANDER => f.wings.iter().any(|w| w.id == *wing),
        _ => f.wings.iter().any(|w| w.id == *wing && w.squads.iter().any(|s| s.id == *squad)),
    });
    if let Some((wing, index, _)) = setup.default_squad {
        f.options.auto_join_squad = f.wings.iter().find(|w| w.name == wing).and_then(|w| w.squads.get(index)).map(|s| s.id);
    } else if f.options.auto_join_squad.is_some_and(|id| !f.wings.iter().any(|w| w.squads.iter().any(|s| s.id == id))) {
        f.options.auto_join_squad = None;
    }
    if let Some(free_move) = setup.is_free_move { f.options.free_move = free_move; }
    if let Some(max) = setup.max_fleet_size { f.max_members = max; }
    if let Some(motd) = setup.motd {
        f.motd = motd;
        events.push(("OnFleetMotdChanged", vec![Value::unicode(f.motd.as_str()), Value::Bool(true)]));
    }
    if old_options != options_value(&f.options) {
        events.push(("OnFleetOptionsChanged", vec![old_options, options_value(&f.options)]));
    }
    for (event, args) in events { broadcast(world, f, None, event, args); }
}
