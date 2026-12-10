//! Authorized freelance-project wire DTOs, with protobuf presence retained.
//! Mirrors freelance project and itemdelivery public descriptors. Kernels own
//! authority, recipients, stored money and custody; no gameplay is implemented here.
use serde::{Deserialize, Serialize};
use crate::lua::content::corporation_projects::model::{Currency, Duration, ExactScalar, Limit, Multiplier, Timestamp};
use crate::lua::content::freelance_projects::model::{Configuration, Version};
pub(crate) type Id = [u8; infinity_core::consts::UUID_LEN];
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Access { Acl(i64), NoAcl(bool) }
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct AgeRestriction { pub minimum: Option<Limit>, pub maximum: Option<Limit> }
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Restrictions { pub age: Option<AgeRestriction>, pub max_committed_participants: u32 }
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Modifiers { pub per_participant: Option<Limit>, pub per_contribution: Option<Limit>, pub multiplier: Option<Multiplier> }
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct CreationCost { pub base_fee: Currency, pub broadcasting_fee: Currency, pub reward_deposit: Currency, pub total_cost: Currency }
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Draft {
    pub name: String, pub description: String, pub target_progress: u64, pub career: i32,
    pub deadline: Option<Timestamp>, pub configuration: Option<Configuration>,
    pub modifiers: Option<Modifiers>, pub restrictions: Option<Restrictions>,
    pub broadcast_locations: Option<Vec<i64>>, pub reward: Option<Currency>,
    pub expected_cost: Option<CreationCost>, pub access: Option<Access>,
}
#[derive(Clone, Debug)]
pub(crate) struct Page { pub size: u32, pub token: String }
#[derive(Clone, Debug)]
pub(crate) enum KnownVersion { Known(Version), NoKnown(bool) }
#[derive(Clone, Debug)]
pub(crate) enum Request {
    Close(Id), Commit(Id), Create(Draft), Broadcasted(Vec<i64>), ActiveForCorporation(i64),
    Active, CommitLimits, Committed, CreationPrices, CreationLimits,
    Inactive { start: Timestamp, duration: Duration, page: Page },
    Participants { project: Id, page: Page }, Stats(Vec<Id>), Get(Id), Manager(Id),
    Unredeemed(Page), Kick { project: Id, participant: i64 }, Redeem(Id), Resign(Id),
    Definitions { major: Option<u32>, known: Option<KnownVersion> },
    Deliver(DeliveryDraft), DeliveryStatus(Id),
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum DeliveryLocation { Station(i64), Structure(i64) }
#[derive(Clone, Debug)]
pub(crate) struct ItemLocation { pub item: i64, pub flag: i64 }
#[derive(Clone, Debug)]
pub(crate) struct DeliveryDraft { pub project: Id, pub delivery_location: Option<DeliveryLocation>, pub item: Option<i64>, pub quantity: u32, pub item_location: Option<ItemLocation> }
#[derive(Clone, Debug)]
pub(crate) enum DeliveryStatus { Escrowed, Succeeded { quantity_delivered: u32, quantity_returned: u32 }, Failed }
#[derive(Clone, Debug)]
pub(crate) enum QuantityCondition { Contribution, Participant, Project }
#[derive(Clone, Debug)]
pub(crate) enum DeliveryError { LocationDoesNotExist, LocationNotInFullPower, CharacterNotDocked, ItemNotOwned, InvalidItemLocation, ItemNotFound, InvalidItemType, QuantityTooHigh { condition: QuantityCondition, max_quantity: u32 }, NotCommitted, NotAllowed, ProjectNotFound }
#[derive(Clone, Debug)]
pub(crate) struct ProjectSnapshot { pub id: Id, pub draft: Draft, pub owner: i64, pub creator: i64, pub state: i32, pub created: Timestamp, pub finished: Option<Timestamp>, pub stats: Stats }
#[derive(Clone, Debug)]
pub(crate) struct Stats { pub project: Id, pub current_progress: u64, pub committed_participants: u32, pub total_participants: u32, pub total_contributors: u32 }
#[derive(Clone, Debug)]
pub(crate) struct Participant { pub character: i64, pub state: i32, pub progress: u64 }
#[derive(Clone, Debug)]
pub(crate) struct Details { pub project: ProjectSnapshot, pub state: i32, pub progress: u64, pub units_unredeemed: u64, pub admin: Option<Access> }
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct CreationLimits { pub max_active_projects_per_corporation: u32, pub max_active_projects_broadcast_per_system: u32, pub max_character_age_days: u32, pub max_broadcasting_locations_per_project: u32, pub max_committed_participants_per_project: u32, pub max_contribution_multiplier: ExactScalar, pub max_project_duration: Duration }
#[derive(Clone, Debug)]
pub(crate) enum Refusal {
    Unspecified, CannotManageProjects, InvalidProjectState, InvalidParticipationState,
    MaxActiveProjects { limit: u32 }, InvalidBroadcastingLocations(Vec<i64>),
    MaxBroadcastProjects { limit: u32, solar_systems: Vec<i64> }, OutdatedMethods,
    OutdatedCost, CannotManageAcl,
    MaxCommittedParticipants, MaxCommittedProjects, InvalidCharacterAge(AgeRestriction), Restricted,
}
#[derive(Clone, Debug)]
pub(crate) enum Response {
    Empty, Created(Id), Details(Details), Projects { ids: Vec<Id>, next: Option<String> },
    Broadcasted(Vec<(i64, Vec<Id>)>), CommitLimits { max_committed_participants_per_project: u32 },
    CreationPrices { base_fee_per_day: Currency, broadcasting_fee_per_day_per_location: Currency },
    CreationLimits(CreationLimits), Participants { participants: Vec<Participant>, next: String },
    Stats(Vec<Stats>), Definitions { version: Version, definitions: Vec<crate::lua::content::freelance_projects::model::Definition> },
    NotModified, NoDefinitions, Refused { status: u32, status_message: &'static str, reason: Refusal },
    Escrowed(Id), DeliveryStatus(DeliveryStatus), DeliveryError(DeliveryError),
}
#[derive(Clone, Debug)]
pub(crate) enum Notice {
    Created { project: ProjectSnapshot, admin: Access }, Completed(Id), Closed(Id), Expired(Id),
    Progressed { project: Id, total_project_progress: u64, total_contributors: u32 },
    ParticipantContributed { project: Id, participant: i64, total_participant_progress: u64 },
    ParticipantRewardRedeemed { project: Id, participant: i64 }, ParticipantKicked { project: Id, participant: i64 },
    ParticipantAdded { project: Id, committed_participants: u32, total_participants: u32 },
    ParticipantRemoved { project: Id, committed_participants: u32 }, AclDeleted { project: Id, acl: i64 },
    ContributionSucceeded { delivery: Id, contributed: u64, remainder: u64 }, ContributionFailed { delivery: Id },
}
