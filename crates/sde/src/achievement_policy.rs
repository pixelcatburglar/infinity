//! Immutable achievement matching rules compiled at startup from ACHV and authored policy.
//! Mirrors achievement parameter AND/OR and progress-union semantics. Definitions
//! use in-memory map/type hierarchies; receipts, times, scoring and rewards are
//! applied by the runtime transaction, never by this pure matcher.
use std::collections::{BTreeMap, BTreeSet};
use anyhow::{ensure, Context, Result};
use infinity_content::{achievements::{Achievements, Id, ProgressMode}, uuid_text};
use serde::Deserialize;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct FactValue { pub value_type: String, pub value: String }
#[derive(Clone, Debug)]
pub struct FactParameter { pub key: String, pub values: Vec<FactValue> }
#[derive(Clone, Debug)]
pub struct Fact {
    pub kind: String,
    pub amount: u64,
    pub parameters: Vec<FactParameter>,
    pub member: Option<FactValue>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ContributionProgress { Cumulative(u64), Members(Vec<FactValue>) }
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Contribution { pub achievement: Id, pub progress: ContributionProgress }
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Binding { pub method: String, pub kind: String, pub enabled: bool }

pub struct Selector { pub key: &'static str, pub values: BTreeSet<FactValue> }
pub struct Rule {
    pub achievement: Id,
    pub mode: ProgressMode,
    pub parameters: Vec<Selector>,
}
pub struct Settlement { pub points: u32, pub reward_ids: Vec<Id> }
pub struct SelectedSettlement { pub source: Id, pub milestone: Id, pub settlement: Settlement }
#[derive(Clone, Copy, Default)]
pub enum Matching { #[default] AllParametersAnyValue }
#[derive(Default)]
pub struct Definitions {
    rules: BTreeMap<String, Vec<Rule>>,
    settlements: BTreeMap<(Id, Id), Settlement>,
    matching: Matching,
}

fn normalized(value_type: &str, value: &str) -> Result<FactValue> {
    let value = if value_type == "achievement" {
        uuid_text::format(&uuid_text::parse(value, uuid_text::Case::Either).context("invalid achievement member UUID")?)
    } else { value.to_owned() };
    Ok(FactValue { value_type: value_type.to_owned(), value })
}
impl Definitions {
    /// Mechanical materialization of the closed compiler's accepted method bindings.
    /// No current catalogue counts or UUID-specific behavior is encoded here.
    pub fn from_compiled(catalogue: &Achievements, bindings: Vec<Binding>, types: &crate::types::Types, map: &crate::map::Map, security_classes: BTreeMap<String, Vec<String>>, matching: Matching) -> Result<Self> {
        let mut methods = BTreeMap::new();
        for binding in bindings {
            ensure!(catalogue.method(&binding.method).is_some(), "policy references unknown achievement method");
            ensure!(!binding.kind.is_empty(), "empty achievement fact kind");
            ensure!(methods.insert(binding.method.clone(), binding).is_none(), "duplicate achievement method policy");
        }
        ensure!(catalogue.methods().all(|method| methods.contains_key(method.id)), "achievement method lacks policy");
        let mut result = Self { matching, ..Self::default() };
        let mut dependencies = BTreeMap::<Id, Vec<Id>>::new();
        for achievement in catalogue.achievements() {
            let binding = methods.get(achievement.method_id).context("missing achievement policy")?;
            let mut parameters = Vec::new();
            for parameter in &achievement.parameters {
                ensure!(!parameter.matchers.is_empty(), "empty achievement matcher alternatives");
                let mut values = BTreeSet::new();
                for matcher in &parameter.matchers {
                    ensure!(!matcher.values.is_empty(), "empty achievement matcher values");
                    for value in &matcher.values {
                        match matcher.value_type {
                            "security_class" => {
                                for system in security_classes.get(*value).context("unknown compiled achievement security class")? {
                                    values.insert(FactValue { value_type: "solarsystem".into(), value: system.clone() });
                                }
                            },
                            "ship_class" => {
                                let class: i32 = value.parse().context("invalid achievement ship class")?;
                                for ty in types.iter().filter(|ty| ty.ship_class == Some(class)) {
                                    values.insert(FactValue { value_type: "ship_type".into(), value: ty.type_id.to_string() });
                                }
                            },
                            "region" | "constellation" => {
                                let id: i64 = value.parse().context("invalid map achievement selector")?;
                                ensure!(if matcher.value_type == "region" { map.region(id).is_some() } else { map.constellation(id).is_some() }, "unknown achievement map selector");
                                for system in map.systems().filter(|system| if matcher.value_type == "region" { system.region_id == Some(id) } else { system.constellation_id == Some(id) }) {
                                    values.insert(FactValue { value_type: "solarsystem".into(), value: system.solar_system_id.to_string() });
                                }
                            },
                            "ore_group" | "item_group" => {
                                let id: i32 = value.parse().context("invalid inventory achievement selector")?;
                                ensure!(types.group(id).is_some(), "unknown achievement inventory group");
                                let value_type = if matcher.value_type == "ore_group" { "ore_type" } else { "item_type" };
                                for id in types.group_types(id) { values.insert(FactValue { value_type: value_type.into(), value: id.to_string() }); }
                            },
                            "achievement" => {
                                let target = uuid_text::parse(value, uuid_text::Case::Either).context("invalid achievement dependency")?;
                                ensure!(catalogue.achievement(&target).is_some(), "unknown achievement dependency");
                                dependencies.entry(achievement.id).or_default().push(target);
                                values.insert(normalized(matcher.value_type, value)?);
                            },
                            _ => { values.insert(normalized(matcher.value_type, value)?); },
                        }
                    }
                }
                parameters.push(Selector { key: parameter.key, values });
            }
            if binding.enabled {
                result.rules.entry(binding.kind.clone()).or_default().push(Rule { achievement: achievement.id, mode: achievement.mode, parameters });
            }
        }
        fn visit(id: Id, edges: &BTreeMap<Id, Vec<Id>>, active: &mut BTreeSet<Id>, done: &mut BTreeSet<Id>) -> Result<()> {
            if done.contains(&id) { return Ok(()); }
            ensure!(active.insert(id), "cyclic achievement completion dependency");
            for target in edges.get(&id).into_iter().flatten() { visit(*target, edges, active, done)?; }
            active.remove(&id);
            done.insert(id);
            Ok(())
        }
        let mut active = BTreeSet::new();
        let mut done = BTreeSet::new();
        for id in dependencies.keys() { visit(*id, &dependencies, &mut active, &mut done)?; }
        Ok(result)
    }
    /// Install the concrete selections returned by Lua, retaining only IDs into
    /// the sole catalogue rather than cloning reward payloads.
    pub fn with_settlements(mut self, catalogue: &Achievements, selected: Vec<SelectedSettlement>) -> Result<Self> {
        let expected = catalogue.achievements().map(|a| a.milestones.len()).sum::<usize>()
            + catalogue.categories().map(|c| c.milestones.len()).sum::<usize>();
        for selected in selected {
            let rewards = if let Some(achievement) = catalogue.achievement(&selected.source) {
                let milestone = achievement.milestones.iter().find(|m| m.id == selected.milestone).context("unknown selected achievement milestone")?;
                ensure!(selected.settlement.points == milestone.category_points, "selected achievement points differ from incremental source");
                &milestone.rewards
            } else {
                let category = catalogue.category(&selected.source).context("unknown selected category")?;
                let milestone = category.milestones.iter().find(|m| m.id == selected.milestone).context("unknown selected category milestone")?;
                ensure!(selected.settlement.points == 0, "category reward cannot award points");
                &milestone.rewards
            };
            let mut seen = BTreeSet::new();
            ensure!(selected.settlement.reward_ids.iter().all(|id| seen.insert(*id) && rewards.iter().any(|reward| reward.id == *id)), "invalid selected achievement reward");
            ensure!(self.settlements.insert((selected.source, selected.milestone), selected.settlement).is_none(), "duplicate selected achievement milestone");
        }
        ensure!(self.settlements.len() == expected, "achievement settlement plan lacks a milestone");
        Ok(self)
    }
    pub fn settlement(&self, source: &Id, milestone: &Id) -> Option<&Settlement> {
        self.settlements.get(&(*source, *milestone))
    }
    pub fn event_kinds(&self) -> impl Iterator<Item = &str> { self.rules.keys().map(String::as_str) }
    pub fn contributions(&self, fact: &Fact) -> Vec<Contribution> {
        let mut result = Vec::new();
        for rule in self.rules.get(&fact.kind).into_iter().flatten() {
            let matches = match self.matching {
                Matching::AllParametersAnyValue => rule.parameters.iter().all(|selector| fact.parameters.iter().filter(|parameter| parameter.key == selector.key)
                    .flat_map(|parameter| &parameter.values).any(|value| selector.values.contains(value))),
            };
            if !matches { continue; }
            let progress = match rule.mode {
                ProgressMode::Cumulative if fact.amount > 0 => ContributionProgress::Cumulative(fact.amount),
                ProgressMode::Cumulative => continue,
                ProgressMode::Set { target_value_type } => {
                    let Some(member) = fact.member.as_ref().filter(|member| member.value_type == target_value_type) else { continue; };
                    ContributionProgress::Members(vec![member.clone()])
                },
                ProgressMode::Checklist { target_parameter } => {
                    let Some(selector) = rule.parameters.iter().find(|selector| selector.key == target_parameter) else { continue; };
                    let Some(parameter) = fact.parameters.iter().find(|parameter| parameter.key == target_parameter) else { continue; };
                    let members: Vec<_> = parameter.values.iter().filter(|value| selector.values.contains(value)).cloned().collect();
                    if members.is_empty() { continue; }
                    ContributionProgress::Members(members)
                },
            };
            result.push(Contribution { achievement: rule.achievement, progress });
        }
        result
    }
}

