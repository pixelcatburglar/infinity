//! Agents and kill missions (eve/client/script/ui/station/agents).
//!
//! The client binds one `agentMgr` moniker per agent (eveMoniker.GetAgent) and talks
//! through `DoAction(actionID) -> ((agentSays, [(actionID, button)]), lastActionInfo)`,
//! then renders the briefing (GetMissionBriefingInfo), objectives
//! (GetMissionObjectiveInfo) and journal bookmarks (GetMyJournalDetails). Offers
//! freeze the integer gross ISK and LP on the mission row: Negotiation scales the
//! ISK quote and the issuing agent's division (Distribution, Mining, Security)
//! scales the LP quote; acceptance and in-flight offers are never repriced, and
//! completion pays the saved amounts.
//! Agents come from the retail agent list (infinity_content::retail). Basic agents offer the
//! shared SDE's kill missions whose dungeon difficulty matches the agent's level.
//! `GetDisabledMissions` returns an empty list. Agent info uses the retail agent
//! list; unbound or non-agent info requests return None.
//!
//! Epic arcs in the shared SDE chain missions across agents: an arc's first step is
//! offered by its agent to anyone who hasn't begun it, and each completed step unlocks
//! the next ones (an agent-interaction step unlocks the branch the pilot chose). Steps are
//! kill missions, talk-to-agent and courier missions (finished at the next step's agent;
//! courier cargo goes to the pilot's hangar on accepting), trade missions (bring the
//! goods back) and agent interactions (a choice of answers). The live server's dungeon layouts never
//! shipped with the client, so a site is a deadspace point above a planet's surface in the
//! agent's system, spawned with that dungeon faction's mission NPCs on first approach.
//! The objective completes once the actor's spawned NPC group is cleared. Site
//! records and group state are held in memory. Startup moves legacy buried mission sites
//! clear of planets.
//! Operators configure basic mission rewards, site placement and NPC spawn distances.
//! Epic arc rewards continue to come from mission data.
//! Space-agent links use persistent server-placed scenes, not mission sites.
//! Career completion queries report false until career-chain progression is supported.
//! Research agents expose persistent, lazily accrued projects and datacore exchanges;
//! their dialogue never enters ordinary delivery or epic-arc mission selection.
mod agent_mgr;
mod epic_arc_status;
pub(crate) mod gm;
mod mechanics;
mod mission_tracker_mgr;
mod sites;
mod runtime;
mod space_agents;
mod research;

use mechanics::*;
use sites::{despawn, ensure_site, objective_done};
#[cfg(all(test, feature = "tests-content"))]
use sites::{group_has_class, spawn_classes};
use super::{combat, off_surface, ship, site_position};


use super::{rand01, rand_dir}; use infinity_service::call::{Call, CallError, CallResult}; use infinity_service::values::keyval;
use crate::client::{Client};
#[cfg(all(test, feature = "tests-content"))]
use infinity_core::consts::{FLAG_HANGAR, TYPE_SOLAR_SYSTEM};
use infinity_core::messages;
use crate::space::{dist};
use infinity_core::vector::V3;
use marshal::Value;
use std::collections::HashMap;
use std::sync::atomic::AtomicI64;
use std::sync::{Mutex, OnceLock};
use tracing::info;
use infinity_social::missions::{Agent, Kind, Mission, STATE_OFFERED, STATE_ACCEPTED};
#[cfg(all(test, feature = "tests-content"))]
use infinity_core::consts::TYPE_CREDITS;
use infinity_social::missions::protocol::*;

/// Owner of mission NPCs from dungeons without a faction (Guristas Pirates).
pub(crate) const GENERIC_NPC_CORP: i64 = 1000127;
/// A ship this close to a site's centre (m) is in it.
const SITE_RADIUS: f64 = 100_000.0;
/// Server design: fallback station radius in metres when its ball is unavailable.
const FALLBACK_STATION_RADIUS: f64 = 5000.0;
/// Temporary item IDs for spawned NPCs.
pub(super) static NEXT_NPC_ID: AtomicI64 = AtomicI64::new(9_000_000_000_000);

// ---------------------------------------------------------------- agents


/// The retail agent list: Rowset lines `[agentID, agentTypeID, divisionID, level, stationID,
/// bloodlineID, corporationID, gender, isLocatorAgent, factionID, solarSystemID]`.
fn agents() -> &'static HashMap<i64, Agent> {
    static AGENTS: OnceLock<HashMap<i64, Agent>> = OnceLock::new();
    AGENTS.get_or_init(|| {
        let mut out = HashMap::new();
        let Some(Value::Instance(_, state)) = infinity_content::retail::cached_call("agentMgr", "GetAgents", &[]) else { return out };
        for line in state.get("lines").and_then(|l| l.items()).unwrap_or_default() {
            let Some(f) = line.items() else { continue };
            let n = |i: usize| f.get(i).and_then(|v| v.as_int()).unwrap_or(0);
            out.insert(n(0), Agent { id: n(0), type_id: n(1), division_id: n(2), level: n(3), station_id: n(4), system_id: n(10), corp_id: n(6), faction_id: n(9) });
        }
        out
    })
}

pub fn agent(id: i64) -> Option<&'static Agent> {
    agents().get(&id)
}

// ---------------------------------------------------------------- missions

pub async fn dispatch(c: &mut Client, call: &Call<'_>) -> Option<CallResult> {
    match call.service {
        "agentMgr" => agent_mgr::dispatch(c, call).await,
        "epicArcStatus" => epic_arc_status::dispatch(c, call).await,
        "missionTrackerMgr" => mission_tracker_mgr::dispatch(c, call).await,
        _ => None,
    }
}

#[cfg(all(test, feature = "tests-content"))] mod tests;
#[cfg(all(test, feature = "tests-social"))]
#[path = "tests/project_fixture.rs"]
pub(in crate::services) mod project_fixture;
