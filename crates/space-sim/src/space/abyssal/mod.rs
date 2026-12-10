//! Ordinary Abyss room actors, using the shared combat and runtime DBuff engines.
//! Mirrors `abyss/client/abyssal_service.py`; sampled plans and durable identities
//! come from the retained content package and game.abyss_* tables. No SQL or Lua
//! runs on a destiny step; crash recovery evacuates rather than restarting combat.
use std::{collections::{BTreeMap, BTreeSet}, sync::Arc};
use infinity_storage::dao::abyssal::types::{Member, Object};
use crate::{db::Db, lua::content::abyssal::model::{CompiledAbyssContent, RoomPlan}, space::System};

pub(crate) mod environment;
pub(crate) mod encounter;
pub(crate) mod hazard;
pub(crate) mod suppressor;

pub(crate) struct Resident {
    pub member: Member,
    pub combat_generation: u64,
    pub transport: Option<i64>,
}

pub(crate) struct Room {
    pub run_id: i64,
    pub generation: i64,
    pub ordinal: i64,
    pub deadline: i64,
    pub content_id: String,
    pub tier: i64,
    pub content: Arc<CompiledAbyssContent>,
    pub plan: RoomPlan,
    pub db: Db,
    pub objects: BTreeMap<i64, Object>,
    /// Plan slot -> stable object ID; child slots are not admitted until action.
    pub npc_ids: Vec<i64>,
    /// Object plan slot -> stable object ID.
    pub scenery_ids: Vec<i64>,
    pub residents: BTreeMap<i64, Resident>,
    pub activated_controllers: BTreeSet<i64>,
    pub environment: environment::State,
    pub suppressors: suppressor::State,
    pub last_destiny_step: Option<i64>,
    pub closing: bool,
    pub initialized: bool,
}

impl Room {
    pub(crate) fn gate_open(&self) -> bool {
        self.objects.values().filter(|o| o.kind == infinity_storage::dao::abyssal::types::ObjectKind::RequiredNpc)
            .all(|o| o.accepted_death_at.is_some())
    }
    pub(crate) fn matches(&self, run: i64, generation: i64) -> bool {
        self.run_id == run && self.generation == generation && !self.closing
    }
}

/// Called after one native one-second evolution, never on every 100ms frame.
pub(crate) fn tick(s: &mut System) {
    let Some(mut room) = s.abyssal.take() else { return };
    if !room.closing && room.last_destiny_step != Some(s.current_time()) {
        room.last_destiny_step = Some(s.current_time());
        environment::sample(s, &mut room);
        hazard::sample(s, &room);
        suppressor::sample(s, &mut room);
    }
    s.abyssal = Some(room);
}

/// Newly admitted NPCs and drones consume current sources before acting.
pub(crate) fn receiver_enter(s: &mut System, id: i64) {
    let Some(mut room) = s.abyssal.take() else { return };
    environment::receiver(s, &mut room, id);
    s.abyssal = Some(room);
}

pub(crate) fn receiver_leave(s: &mut System, id: i64) {
    let Some(mut room) = s.abyssal.take() else { return };
    environment::remove_receiver(s, &mut room, id);
    s.abyssal = Some(room);
}

pub(crate) fn vila_action(s: &mut System, controller: i64) {
    let Some(mut room) = s.abyssal.take() else { return };
    encounter::first_action(s, &mut room, controller);
    s.abyssal = Some(room);
}

pub(crate) fn accepted_death(s: &mut System, object: Object) {
    let Some(mut room) = s.abyssal.take() else { return };
    if room.matches(object.run_id, object.generation) && room.ordinal == object.room {
        let id = object.object_id;
        room.objects.insert(id, object);
        encounter::controller_died(s, &mut room, id);
        environment::remove_source(s, &mut room, id);
        if room.gate_open() {
            for (slot, plan) in room.plan.objects.iter().enumerate() {
                if plan.kind == crate::lua::content::abyssal::model::ObjectKind::Gate {
                    let gate = room.scenery_ids[slot];
                    s.publish_slim_field(gate, "isAbyssGateOpen", Some(marshal::Value::Bool(true)));
                }
            }
        }
    }
    s.abyssal = Some(room);
}
