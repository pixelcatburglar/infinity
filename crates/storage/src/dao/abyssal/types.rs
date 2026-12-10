//! Typed ordinary Abyss identities. Times and durations use client FILETIME units.
//! Sampled JSON is serialized RunPlan, never a catalogue of static definitions.
use crate::Error;
use serde::{Deserialize, Serialize};

macro_rules! state {
    ($name:ident { $($variant:ident => $value:literal),+ $(,)? }) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
        pub enum $name { $($variant),+ }
        impl $name {
            pub fn as_str(self) -> &'static str { match self { $(Self::$variant => $value),+ } }
            pub(super) fn parse(value: &str) -> Result<Self, Error> {
                match value { $($value => Ok(Self::$variant),)+ _ => Err(Error::Progress(anyhow::anyhow!("invalid Abyss state: {value}"))) }
            }
        }
    }
}
state!(RunState { Open => "open", Running => "running", Evacuating => "evacuating", Completed => "completed", Lost => "lost", Evacuated => "evacuated", Expired => "expired" });
state!(MemberState { Eligible => "eligible", Inside => "inside", Returned => "returned", Lost => "lost", Evacuated => "evacuated", Excluded => "excluded" });
state!(ObjectKind { Entrance => "entrance", InnerGate => "inner_gate", EndGate => "end_gate", RequiredNpc => "required_npc", OptionalNpc => "optional_npc", LootTarget => "loot_target", Scenery => "scenery" });

#[derive(Clone, Debug, PartialEq)]
pub struct Origin { pub system_id: i64, pub x: f64, pub y: f64, pub z: f64 }
#[derive(Clone, Debug)]
pub struct Run {
    pub run_id: i64,
    pub generation: i64,
    pub revision: i64,
    pub owner_id: i64,
    pub mode_id: i64,
    pub tier: i64,
    pub weather: i64,
    pub content_version: String,
    pub content_digest: String,
    pub sampled_plan: serde_json::Value,
    pub origin: Origin,
    pub created_at: i64,
    pub entrance_expires_at: i64,
    pub duration: i64,
    pub started_at: Option<i64>,
    pub deadline: Option<i64>,
    pub entrance_open: bool,
    pub state: RunState,
    pub finished_at: Option<i64>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Member {
    pub run_id: i64,
    pub character_id: i64,
    pub ship_id: i64,
    pub generation: i64,
    pub revision: i64,
    /// None until first entry; room numbers are 1, 2, 3.
    pub room: Option<i64>,
    pub state: MemberState,
    pub entered_at: Option<i64>,
    pub finished_at: Option<i64>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Room {
    pub run_id: i64,
    pub room: i64,
    pub system_id: i64,
    pub generation: i64,
    pub revision: i64,
    pub activated: bool,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Lease { pub system_id: i64, pub run_id: i64, pub room: i64, pub generation: i64 }
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Object {
    pub object_id: i64,
    pub run_id: i64,
    pub room: i64,
    pub generation: i64,
    pub revision: i64,
    pub kind: ObjectKind,
    pub accepted_death_at: Option<i64>,
    pub loot_claimed_at: Option<i64>,
}

/// CAS identity captured by the actor/session boundary, not reloaded per tick.
#[derive(Clone, Copy, Debug)]
pub struct MemberKey { pub run_id: i64, pub character_id: i64, pub ship_id: i64, pub generation: i64, pub revision: i64 }
impl Member {
    pub fn key(&self) -> MemberKey { MemberKey { run_id: self.run_id, character_id: self.character_id, ship_id: self.ship_id, generation: self.generation, revision: self.revision } }
}
