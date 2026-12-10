//! Invocation-bound adapters for the six exact ordinary Abyss remote calls.
//! The captured identity, operation and typed package are never editable by Lua.
//! Gameplay uses the shared transfer/loss owners; diagnostics use the same frozen
//! room generator without database writes or object publication.
use crate::{client::Client, lua::content::PinnedPolicy, services::abyssal};
use infinity_service::{call::{Call, CallError, CallResult}, identity::Identity, values::keyval};
use marshal::Value;

enum Operation { Deploy { item: i64, mode: i64 }, Gate { id: i64, kind: abyssal::access::GateKind }, Ready, Report { tier: i64, table: i64, repetitions: i64 } }
pub(crate) struct Invocation { operation: Operation, identity: Identity, user: i64, pin: PinnedPolicy }

pub(crate) fn claimed(call: &Call<'_>) -> bool {
    matches!((call.service, call.method),
        ("abyssalMgr", "AbyssalEntranceDeployment" | "AbyssalEntranceGateActivation" | "AbyssalGateActivation" | "AbyssalEndGateActivation" | "ClientIsReady")
        | ("abyssal_content_manager", "generate_abyss_npc_spawn_report"))
}
impl Invocation {
    pub(crate) fn capture(client: &Client, call: &Call<'_>, pin: PinnedPolicy) -> Result<Self, CallError> {
        if call.service == "abyssal_content_manager"
            && client.login.role & (infinity_core::consts::GM_ROLES | infinity_core::consts::ROLE_QA) == 0 {
            return Err(infinity_service::call::notify_error(infinity_core::messages::gm::GM_ROLE_REQUIRED));
        }
        let bad = || abyssal::refusal(abyssal::INVALID);
        let operation = match (call.service, call.method, call.args) {
            ("abyssalMgr", "AbyssalEntranceDeployment", [Value::Int(item), Value::Int(mode)]) if *item > 0 && *mode > 0 => Operation::Deploy { item: *item, mode: *mode },
            ("abyssalMgr", "AbyssalEntranceGateActivation", [Value::Int(id)]) if *id > 0 => Operation::Gate { id: *id, kind: abyssal::access::GateKind::Entrance },
            ("abyssalMgr", "AbyssalGateActivation", [Value::Int(id)]) if *id > 0 => Operation::Gate { id: *id, kind: abyssal::access::GateKind::Inner },
            ("abyssalMgr", "AbyssalEndGateActivation", [Value::Int(id)]) if *id > 0 => Operation::Gate { id: *id, kind: abyssal::access::GateKind::End },
            ("abyssalMgr", "ClientIsReady", []) => Operation::Ready,
            ("abyssal_content_manager", "generate_abyss_npc_spawn_report", [Value::Int(tier), Value::Int(table), Value::Int(repetitions)])
                if *tier >= 0 && *table > 0 && [1, 5, 10, 20, 50].contains(repetitions)
                && client.login.role & (infinity_core::consts::GM_ROLES | infinity_core::consts::ROLE_QA) != 0 => Operation::Report { tier: *tier, table: *table, repetitions: *repetitions },
            _ => return Err(bad()),
        };
        if pin.abyssal().is_none() { return Err(bad()); }
        Ok(Self { operation, identity: Identity::from_session(&client.session), user: client.login.user_id, pin })
    }
    pub(super) async fn run(self, client: &mut Client) -> CallResult {
        // Keep the cross-system future off the shared dispatch stack.
        Box::pin(async move {
        let current = Identity::from_session(&client.session);
        if self.user != client.login.user_id || self.identity.char_id != current.char_id || self.identity.ship_id != current.ship_id
            || self.identity.system_id != current.system_id || self.identity.station_id != current.station_id || self.identity.corp_id != current.corp_id {
            return Err(abyssal::refusal(abyssal::INVALID));
        }
        let content = self.pin.abyssal().ok_or_else(|| abyssal::refusal(abyssal::INVALID))?.clone();
        match self.operation {
            Operation::Report { tier, table, repetitions } => {
                let seed = crate::lua::content::abyssal::report::diagnostic_seed(self.pin.version(), self.pin.fingerprint(), tier, table, repetitions);
                let report = content.generate_spawn_report(tier, table, repetitions, seed).map_err(|_| abyssal::refusal(abyssal::INVALID))?;
                return Ok(spawn_report(report));
            }
            Operation::Deploy { item, mode } => {
                let mut eligible = crate::services::fleets::command_burst_members(self.identity.char_id);
                if !eligible.contains(&self.identity.char_id) { eligible.push(self.identity.char_id); }
                eligible.sort_unstable();
                let digest = infinity_core::hash::sha256_hex(self.pin.fingerprint());
                let prepared = abyssal::entry::prepare(&client.db, &client.world, &self.identity, item, mode, eligible, content, digest).await?;
                abyssal::entry::deploy(&client.db, &client.world, &self.identity, prepared).await?;
            }
            Operation::Gate { id, kind } => abyssal::access::activate(&client.db, &client.world, &self.identity, id, kind).await?,
            Operation::Ready => abyssal::presence::ready(&client.world, &self.identity).await?,
        }
        if let Some(live) = client.world.online_session(self.identity.char_id) {
            if let Some(system) = live.system_id.filter(|system| Some(*system) != self.identity.system_id) {
                let row = client.sde.map.system(system).ok_or_else(|| abyssal::refusal(abyssal::INVALID))?;
                let constellation = row.constellation_id.ok_or_else(|| abyssal::refusal(abyssal::INVALID))?;
                let region = row.region_id.ok_or_else(|| abyssal::refusal(abyssal::INVALID))?;
                client.leave_space();
                client.change_session(vec![("solarsystemid", Value::Int(system)), ("solarsystemid2", Value::Int(system)),
                    ("constellationid", Value::Int(constellation)), ("regionid", Value::Int(region))]);
            }
        }
        Ok(Value::None)
        }).await
    }
}
fn spawn_report(report: crate::lua::content::abyssal::report::SpawnReport) -> Value {
    keyval(vec![
        ("difficulty_tier", Value::Int(report.difficulty_tier)), ("spawn_table_id", Value::Int(report.spawn_table_id)),
        ("average_spawn_points", Value::Float(report.average_spawn_points)), ("average_spent_points", Value::Float(report.average_spent_points)),
        ("average_remaining_points", Value::Float(report.average_remaining_points)), ("average_number_of_npcs", Value::Float(report.average_number_of_npcs)),
        ("unsupported_tag_names", Value::unicode(report.unsupported_tag_names)), ("unsupported_tags", Value::list(report.unsupported_tags.into_iter().map(Value::Int))),
        ("spawns", Value::list(report.spawns.into_iter().map(|spawn| keyval(vec![
            ("npc_fleet_type_name", Value::unicode(spawn.npc_fleet_type_name)), ("npc_fleet_type_id", Value::Int(spawn.npc_fleet_type_id)),
            ("group_behavior_name", Value::unicode(spawn.group_behavior_name)), ("group_behavior_id", Value::Int(spawn.group_behavior_id)),
            ("spawn_points", Value::Int(spawn.spawn_points)), ("spent_points", Value::Int(spawn.spent_points)), ("remaining_points", Value::Int(spawn.remaining_points)),
            ("npc_fleet_spawn_tag_names", Value::unicode(spawn.npc_fleet_spawn_tag_names)), ("npc_fleet_spawn_tags", Value::list(spawn.npc_fleet_spawn_tags.into_iter().map(Value::Int))),
            ("npcs", Value::list(spawn.npcs.into_iter().map(|npc| keyval(vec![
                ("type_id", Value::Int(i64::from(npc.type_id))), ("quantity", Value::Int(npc.quantity)),
                ("behavior_name", Value::unicode(npc.behavior_name)), ("behavior_id", Value::Int(npc.behavior_id)),
                ("cost", Value::Int(npc.cost)), ("total_cost", Value::Int(npc.total_cost)), ("weight", Value::Int(npc.weight)),
                ("npc_tag_names", Value::unicode(npc.npc_tag_names)), ("npc_tags", Value::list(npc.npc_tags.into_iter().map(Value::Int))),
            ])))),
        ])))),
    ])
}
