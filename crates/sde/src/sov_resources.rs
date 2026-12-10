//! Immutable planet and star resource definitions from the compatibility SDE.
//! Mirrors `sovereignty/resource/client/messenger.py`; split production is a
//! definition only. Skyhook stock, allocation and workforce networks are not modeled here.
use std::collections::BTreeMap;
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
/// google.protobuf.Duration's inclusive seconds limit.
const DURATION_MAX_SECONDS: i64 = 315_576_000_000;
/// The resource protocol expresses the secured split in percent.
const PERCENT_MAX: i64 = 100;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reagent {
    pub type_id: i64,
    pub cycle_period: i64,
    pub amount_per_cycle: i64,
    pub secured_capacity: i64,
    pub secured_percentage: i64,
    pub unsecured_capacity: i64,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Planet { pub planet: i64, pub power: i64, pub workforce: i64, pub reagents: Vec<Reagent> }
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Star { pub star: i64, pub power: i64 }
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Resources { pub planets: Vec<Planet>, pub stars: Vec<Star> }

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Fragment {
    #[serde(rename = "_key")]
    id: i64,
    power: Option<i64>,
    workforce: Option<i64>,
    reagent: Option<Reagent>,
}
fn quantity(value: i64) -> Result<()> { ensure!(value >= 0, "negative resource quantity"); Ok(()) }
impl Resources {
    /// Reassembles distinct fields of the same planet; duplicate fields are errors,
    /// including equal duplicates. Absence of a reagent means no reagent production.
    pub fn from_rows(planets: Vec<String>, stars: Vec<String>) -> Result<Self> {
        let mut fragments: BTreeMap<i64, Fragment> = BTreeMap::new();
        for row in planets {
            let row: Fragment = serde_json::from_str(&row).context("invalid planet resource row")?;
            ensure!(row.id > 0 && (row.power.is_some() || row.workforce.is_some() || row.reagent.is_some()), "empty planet resource row");
            let target = fragments.entry(row.id).or_insert(Fragment { id: row.id, power: None, workforce: None, reagent: None });
            if let Some(value) = row.power { ensure!(target.power.replace(value).is_none(), "duplicate planet power"); }
            if let Some(value) = row.workforce { ensure!(target.workforce.replace(value).is_none(), "duplicate planet workforce"); }
            if let Some(value) = row.reagent { ensure!(target.reagent.replace(value).is_none(), "duplicate planet reagent"); }
        }
        let planets = fragments.into_values().map(|row| Ok(Planet {
            planet: row.id, power: row.power.context("missing planet power")?,
            workforce: row.workforce.context("missing planet workforce")?, reagents: row.reagent.into_iter().collect(),
        })).collect::<Result<Vec<_>>>()?;
        let mut values = BTreeMap::new();
        for row in stars {
            let row: Fragment = serde_json::from_str(&row).context("invalid star resource row")?;
            ensure!(row.workforce.is_none() && row.reagent.is_none(), "unexpected star resource field");
            ensure!(values.insert(row.id, Star { star: row.id, power: row.power.context("missing star power")? }).is_none(), "duplicate star");
        }
        let result = Self { planets, stars: values.into_values().collect() };
        result.validate()?;
        Ok(result)
    }
    pub fn validate_references(&self, map: &crate::map::Map, types: &crate::types::Types) -> Result<()> {
        for row in &self.planets {
            ensure!(map.celestial(row.planet).is_some_and(|body| body.group_id == Some(i64::from(infinity_core::consts::GROUP_PLANET))), "unknown resource planet");
            for reagent in &row.reagents {
                ensure!(i32::try_from(reagent.type_id).ok().and_then(|id| types.get(id)).is_some(), "unknown resource reagent type");
            }
        }
        for row in &self.stars {
            ensure!(map.celestial(row.star).is_some_and(|body| body.group_id == Some(i64::from(infinity_core::consts::GROUP_SUN))), "unknown resource star");
        }
        Ok(())
    }
    pub fn validate(&self) -> Result<()> {
        ensure!(!self.planets.is_empty() && !self.stars.is_empty(), "missing resource dataset");
        ensure!(self.planets.windows(2).all(|w| w[0].planet < w[1].planet) && self.stars.windows(2).all(|w| w[0].star < w[1].star), "unsorted or duplicate resource identifiers");
        for row in &self.planets {
            ensure!(row.planet > 0, "invalid planet identifier"); quantity(row.power)?; quantity(row.workforce)?;
            for reagent in &row.reagents {
                ensure!(reagent.type_id > 0 && reagent.type_id <= i64::from(u32::MAX), "invalid reagent type");
                ensure!(reagent.cycle_period > 0 && reagent.cycle_period <= DURATION_MAX_SECONDS, "invalid protobuf Duration");
                ensure!((0..=PERCENT_MAX).contains(&reagent.secured_percentage), "invalid secured percentage");
                for value in [reagent.amount_per_cycle, reagent.secured_capacity, reagent.unsecured_capacity] {
                    ensure!(u32::try_from(value).is_ok(), "reagent quantity does not fit protocol");
                }
            }
        }
        for row in &self.stars { ensure!(row.star > 0, "invalid star identifier"); quantity(row.power)?; }
        Ok(())
    }
}
