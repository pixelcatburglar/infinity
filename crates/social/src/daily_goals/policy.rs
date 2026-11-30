//! Closed daily-goal policy inputs over immutable authored definitions.
//! Lua execution and retained runtime admission are supplied by the server.
use super::{model::{Category, Definitions, Owner, Period}, Error};
/// Server safety ceiling for bounded planner collections and identifiers.
pub const MAX_PLAN_ENTRIES: usize = 64;

#[derive(Clone, Debug, Default)]
pub struct FactInput {
    pub method: String,
    pub system: Option<u64>, pub type_id: Option<i32>,
    pub character: Option<u64>, pub corporation: Option<u64>, pub alliance: Option<u64>, pub faction: Option<u64>,
    pub facility: Option<u64>,
    /// Trusted facility kind: true for station, false for structure, None if unproven.
    pub facility_is_station: Option<bool>,
    pub owner: Option<Owner>, pub signature: Option<u64>, pub archetype: Option<u64>,
    pub goal: Option<String>, pub category: Option<Category>, pub period: Option<Period>,
}
#[derive(Clone, Debug)]
pub struct Candidate { pub key: String, pub template: String }
#[derive(Clone, Debug)]
pub struct MatchInput { pub fact: FactInput, pub candidates: Vec<Candidate> }
#[derive(Clone, Debug)]
pub struct AssignInput { pub entropy: [u64; 4] }
#[derive(Clone, Debug)]
pub struct CascadeInput { pub ordinary_ids: Vec<String>, pub bonus_dates: Vec<String> }
#[derive(Clone, Debug)]
pub struct Projection { pub key: String, pub selected: bool }
#[derive(Clone, Debug)]
pub struct ProjectInput { pub entries: Vec<Projection> }
#[derive(Debug, PartialEq, Eq)]
pub struct KeysPlan { pub keys: Vec<String> }
#[derive(Debug, PartialEq, Eq)]
pub struct CascadePlan { pub bonus: u64, pub month: u64 }

/// One immutable winning package; implementations execute outside SQL/actor locks.
pub trait Policy: Clone + Send + Sync {
    fn namespace(&self) -> &str;
    fn version(&self) -> &str;
    fn fingerprint(&self) -> &[u8];
    fn definitions(&self) -> Option<&Definitions>;
    fn assign(&self, input: &AssignInput) -> Result<KeysPlan, Error>;
    fn matches(&self, input: &MatchInput) -> Result<KeysPlan, Error>;
    fn cascade(&self, input: &CascadeInput) -> Result<CascadePlan, Error>;
    fn project(&self, input: &ProjectInput) -> Result<KeysPlan, Error>;
}

/// Retained resolution reads the real upper publication registry, never a copied cache.
pub trait Retained {
    type Pin: Policy;
    fn resolve(&self, namespace: &str, version: &str) -> Result<Self::Pin, Error>;
}

/// Borrowed query resources; no runtime state or connection pool is duplicated.
pub struct Resources<'a, D: ?Sized, R: ?Sized> { pub db: &'a D, pub policies: &'a R }
