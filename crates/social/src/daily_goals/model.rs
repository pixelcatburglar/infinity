//! Immutable daily-goal definitions and stored contribution/reward values.
//! Mirrors `dailygoals/client/utils.py`; serde fields are the persisted content contract.
//! Parsing authored classifications and activation/retained policy validation stay with the runtime.
use serde::{Deserialize, Serialize};
use infinity_core::isk::IskAmount;

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Definitions {
    pub version: String,
    pub source: String,
    pub ordinary: Vec<Template>,
    pub slot_pools: Vec<Vec<String>>,
    pub bonus: Template,
    pub monthly_base: Vec<Template>,
    pub monthly_omega: Vec<Template>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Career { None, Enforcer, Explorer, Industrialist, SoldierOfFortune }
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Category { #[default] Ordinary, Bonus, Month }

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Template {
    #[serde(default)]
    pub category: Category,
    #[serde(default)]
    pub omega_required: bool,
    pub key: String,
    pub target: u64,
    pub career: Career,
    pub method: Method,
    pub rewards: Vec<Reward>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Reward {
    Isk { amount: IskAmount },
    Evermark { amount: u64 },
    SkillPoints { amount: u32 },
    Item { type_id: i32, amount: u32 },
    Plex { whole_units: u64 },
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Matcher {
    Any,
    Id { id: u64 },
    Type { id: i32 },
    Character { id: u64 },
    Corporation { id: u64 },
    Alliance { id: u64 },
    Faction { id: u64 },
    Station { id: u64 },
    Structure { id: u64 },
    Ordinary,
    Bonus,
    Month,
    Goal { uuid: String },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Owner { Any, Character, Corporation }
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Period { Day, Month }

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SystemEntry { pub system: Matcher }
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CombatEntry { pub system: Matcher, pub ship: Matcher, pub identity: Matcher }
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct MiningEntry { pub system: Matcher, pub ore: Matcher }
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ScanEntry { pub system: Matcher, pub signature: Matcher }
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ManufacturingEntry { pub owner: Owner, pub facility: Matcher, pub item: Matcher }
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct LoyaltyEntry { pub corporation: Matcher }
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CompletionEntry { pub goal: Matcher, pub category: Matcher, pub period: Period }
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct WarfareEntry { pub faction: Matcher, pub system: Matcher, pub archetype: Matcher }

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Method {
    KillNpc { entries: Vec<SystemEntry> },
    DamageShip { entries: Vec<CombatEntry> },
    MineOre { entries: Vec<MiningEntry> },
    CaptureFwComplex { entries: Vec<WarfareEntry> },
    DefendFwComplex { entries: Vec<WarfareEntry> },
    RemoteRepairArmor { entries: Vec<CombatEntry> },
    RemoteRepairShields { entries: Vec<CombatEntry> },
    ScanSignature { entries: Vec<ScanEntry> },
    ManufactureItem { entries: Vec<ManufacturingEntry> },
    CompleteGoal { entries: Vec<CompletionEntry> },
    SalvageWreck { entries: Vec<SystemEntry> },
    EarnLoyaltyPoints { entries: Vec<LoyaltyEntry> },
    SpaceJump,
}

impl Method {
    pub fn metadata_key(&self) -> &'static str {
        match self {
            Self::KillNpc { .. } => "KillNPC", Self::DamageShip { .. } => "DamageShip", Self::MineOre { .. } => "MineOre",
            Self::CaptureFwComplex { .. } => "CaptureFWComplex", Self::DefendFwComplex { .. } => "DefendFWComplex",
            Self::RemoteRepairArmor { .. } => "RemoteRepairArmor", Self::RemoteRepairShields { .. } => "RemoteRepairShields",
            Self::ScanSignature { .. } => "ScanSignature", Self::ManufactureItem { .. } => "ManufactureItem",
            Self::CompleteGoal { .. } => "CompleteGoal", Self::SalvageWreck { .. } => "SalvageWreck",
            Self::EarnLoyaltyPoints { .. } => "EarnLoyaltyPoints", Self::SpaceJump => "SpaceJump",
        }
    }
}
impl Definitions {
    pub fn ordinary(&self) -> &[Template] { &self.ordinary }
    pub fn slot_pools(&self) -> &[Vec<String>] { &self.slot_pools }
    pub fn bonus(&self) -> &Template { &self.bonus }
    pub fn monthly_base(&self) -> &[Template] { &self.monthly_base }
    pub fn monthly_omega(&self) -> &[Template] { &self.monthly_omega }
    pub fn template(&self, key: &str) -> Option<&Template> {
        self.ordinary.iter().chain(std::iter::once(&self.bonus)).chain(&self.monthly_base).chain(&self.monthly_omega).find(|t| t.key == key)
    }
}

#[cfg(test)] mod tests;
