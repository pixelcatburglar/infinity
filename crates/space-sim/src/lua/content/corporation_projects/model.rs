//! Canonical corporation-project drafts and exact wire operands.
//! Mirrors `corporation/client/goals/goalMessenger.py` and the goal descriptors.
//! These values contain no authorization, wallet state or settlement authority.
use std::collections::BTreeMap;
use serde::{Deserialize, Serialize};
use infinity_core::binary_amount::BinaryAmount;

/// Protobuf Currency's nanos per whole ISK, not a wallet rounding quantum.
pub(crate) const NANOS_PER_UNIT: i128 = 1_000_000_000;
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Currency { pub units: i64, pub nanos: i32 }
impl Currency {
    pub fn nanounits(self) -> i128 { i128::from(self.units) * NANOS_PER_UNIT + i128::from(self.nanos) }
    pub fn validate(self) -> anyhow::Result<()> {
        anyhow::ensure!(self.nanos.unsigned_abs() < NANOS_PER_UNIT as u32, "invalid currency nanos");
        anyhow::ensure!((self.units >= 0 && self.nanos >= 0) || (self.units <= 0 && self.nanos <= 0), "inconsistent currency signs");
        Ok(())
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ExactScalar { pub bits: u64, pub exact: BinaryAmount }
impl ExactScalar {
    pub fn from_wire(value: f64) -> anyhow::Result<Self> {
        Ok(Self { bits: value.to_bits(), exact: BinaryAmount::from_f64(value)? })
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Timestamp { pub seconds: i64, pub nanos: i32 }
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Duration { pub seconds: i64, pub nanos: i32 }
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Expiry { NoExpiry(bool), At(Timestamp) }
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Limit { Unlimited(bool), Limited(u64) }
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Multiplier { Default(bool), Scalar(ExactScalar) }
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub(crate) enum Method {
    Manual, DamageShip, DeliverItem, KillNPC, MineOre, ManufactureItem,
    DestroyPlayerShip, CaptureFacWarComplex, DefendFacWarComplex,
    RemoteRepairShield, RemoteRepairArmor, ScanSignature, SalvageWreck,
    EarnLoyaltyPoints, ShipLoss, ShipInsurance,
    HarvestGas, HackContainer, WarpScramble, CompleteGoal, EarnEverMarks, SpaceJump,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub(crate) enum Filter {
    SolarSystem, Constellation, Region, ShipType, ShipClass, ItemType, ItemGroup,
    Character, Corporation, Alliance, Faction, Office, Facility, FacilityKind,
    OwnerKind, SignatureType, Archetype, Issuer, Conflict, HackKind,
}
/// Closed matcher tree: conjunction within a method, alternatives within sets.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Predicate { Any(bool), Equal(Filter, i64), All(Vec<Predicate>), OneOf(Vec<Predicate>) }
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct MethodConfig {
    pub method: Method,
    pub wire_field: String,
    pub predicate: Predicate,
    pub include_implants: bool,
    /// Original canonical protobuf, used only for roundtrip display, never matching.
    pub wire: Vec<u8>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct RewardPool { pub period: i32, pub amount: Option<Currency> }
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct LegacyReward { pub period: i32, pub wire: Vec<u8> }
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Draft {
    pub name: String, pub description: String, pub desired_progress: u64,
    pub configuration: MethodConfig, pub expiry: Option<Expiry>,
    pub participation: Option<Limit>, pub coverage: Option<Limit>,
    pub multiplier: Option<Multiplier>, pub career: i32, pub initial_progress: u64,
    pub rewards: Vec<LegacyReward>, pub reward_pools: Vec<RewardPool>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Fact { pub method: Method, pub fields: BTreeMap<Filter, Vec<i64>> }
