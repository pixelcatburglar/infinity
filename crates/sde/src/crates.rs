//! Immutable crate presentation catalogue, loaded from native crate rows and server policy.
//! The client crate service consumes preview directories; native rows and embedded JSONL
//! provide their data. Complete native choices and deterministic ordinary reward
//! lists retain quantity and binding. Special references require a complete,
//! SDE-validated authored catalogue; unresolved and random rewards fail closed.
use std::collections::{BTreeMap, HashMap};

use crate::{rows::crates::NativeRow, types::Types};

mod native;
mod policy;
pub mod rewards;

pub struct Crates {
    defs: Vec<Definition>,
    by_id: HashMap<i32, usize>,
    pub rewards: rewards::Rewards,
}

pub struct Definition {
    pub type_id: i32,
    pub splash: String,
    native: Option<native::NativeDefinition>,
    policy: Option<policy::Policy>,
    unavailable: Option<Unavailable>,
    authored_special: bool,
}

/// One authoritative reward, including its recipient-binding policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Choice {
    pub type_id: i32,
    pub quantity: i64,
    pub soulbound: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unavailable {
    Metadata,
    UnknownType,
    Ambiguous,
    Malformed,
}

impl Crates {
    pub fn from_rows(rows: Vec<NativeRow>, policy: &str, types: &Types) -> anyhow::Result<Self> {
        let policies = policy::parse(policy, types)?;
        let native = native::parse(rows, types);
        Ok(Self::compose(native, policies, |id| types.get(id).is_some()))
    }

    /// Attach explicit server rewards once at startup; native references remain authoritative.
    pub fn with_rewards(mut self, text: &str, types: &Types) -> anyhow::Result<Self> {
        self.rewards = rewards::Rewards::parse(text, types)?;
        for id in self.rewards.fittings.keys() {
            anyhow::ensure!(self.defs.iter().filter_map(|definition| definition.native.as_ref()).any(|native| native.fittings.contains(id)), "authored fitting {id} has no native crate reference");
        }
        for id in self.rewards.skill_bundles.keys() {
            anyhow::ensure!(self.defs.iter().filter_map(|definition| definition.native.as_ref()).any(|native| native.skill_bundle == Some(*id)), "authored skill bundle {id} has no native crate reference");
        }
        for definition in &mut self.defs {
            let Some(native) = &definition.native else { continue };
            if !native.special || native.ambiguous || native.malformed || native.race_based
                || native.reference_count != native.fittings.len() + usize::from(native.skill_bundle.is_some())
                || !native.custom.is_empty() { continue; }
            if native.fittings.iter().all(|id| self.rewards.fittings.contains_key(id))
                && native.skill_bundle.is_none_or(|id| self.rewards.skill_bundles.contains_key(&id)) {
                definition.authored_special = true;
                definition.unavailable = None;
            }
        }
        Ok(self)
    }

    fn compose(
        native: native::NativeCatalogue,
        mut policies: BTreeMap<i32, policy::Policy>,
        known_type: impl Fn(i32) -> bool,
    ) -> Self {
        let mut defs = Vec::with_capacity(native.definitions.len() + policies.len());
        let mut source_rows = native.untyped_rows.len();
        let untyped = native.untyped_rows.len();
        let (mut native_custom, mut native_fixed, mut unknown, mut native_conflicts, mut malformed, mut special) = (0, 0, 0, 0, 0, 0);
        let (mut resolved_by_policy, mut unresolved_conflicts) = (0, 0);
        let (mut references, mut missing_fields, mut empty_fields, mut custom_fields, mut fixed_fields, mut native_bound) = (0, 0, 0, 0, 0, 0);
        for mut row in native.definitions {
            source_rows += row.source_keys.len();
            references += row.reference_count;
            missing_fields += row.missing_fields;
            empty_fields += row.empty_fields;
            custom_fields += usize::from(row.custom_present);
            fixed_fields += usize::from(row.ordinary_present);
            native_custom += usize::from(!row.custom.is_empty());
            native_fixed += usize::from(!row.ordinary.is_empty());
            native_bound += row.custom.iter().chain(&row.ordinary).filter(|r| r.soulbound).count();
            let is_known = known_type(row.type_id);
            unknown += usize::from(!is_known);
            native_conflicts += usize::from(row.ambiguous);
            malformed += usize::from(row.malformed);
            special += usize::from(row.special);
            let policy = policies.remove(&row.type_id);
            let unavailable = if !is_known { Some(Unavailable::UnknownType) }
                else if row.ambiguous && policy.is_none() { Some(Unavailable::Ambiguous) }
                else if row.special { Some(Unavailable::Metadata) }
                else if row.malformed { Some(Unavailable::Malformed) }
                else { None };
            if row.ambiguous {
                resolved_by_policy += usize::from(unavailable.is_none());
                unresolved_conflicts += usize::from(unavailable.is_some());
            }
            let type_id = row.type_id;
            defs.push(Definition {
                type_id,
                splash: std::mem::take(&mut row.splash),
                native: Some(row),
                policy,
                unavailable,
                authored_special: false,
            });
        }
        for (type_id, policy) in policies {
            defs.push(Definition { type_id, splash: String::new(), native: None, policy: Some(policy), unavailable: None, authored_special: false });
        }
        defs.sort_unstable_by_key(|d| d.type_id);
        let by_id = defs.iter().enumerate().map(|(i, d)| (d.type_id, i)).collect();
        let (mut policy_count, mut policy_entries, mut policy_bound, mut policy_groups, mut policy_draws) = (0usize, 0usize, 0usize, 0usize, 0u64);
        for policy in defs.iter().filter_map(|d| d.policy.as_ref()) {
            let summary = policy.summary();
            policy_count += 1;
            policy_entries += summary.entries;
            policy_bound += summary.bound_entries;
            policy_groups += summary.groups;
            policy_draws += u64::from(summary.draws);
        }
        tracing::info!(target: "infinity_server::sde::crates", definitions = defs.len(), source_rows, untyped, policies = policy_count,
            native_custom, native_fixed, unknown, native_conflicts, resolved_by_policy, unresolved_conflicts, malformed, special,
            references, missing_fields, empty_fields, custom_fields, fixed_fields,
            native_bound, policy_entries, policy_bound, policy_groups, policy_draws,
            "crate catalogue loaded");
        Self { defs, by_id, rewards: rewards::Rewards::default() }
    }

    pub fn get(&self, id: i32) -> Option<&Definition> {
        self.by_id.get(&id).map(|&i| &self.defs[i])
    }

    pub fn iter(&self) -> impl Iterator<Item = &Definition> { self.defs.iter() }
}

impl Definition {
    /// Only a complete authored catalogue can resolve native special references.
    pub fn special_rewards(&self) -> Option<(&[i32], Option<i32>)> {
        self.native.as_ref().filter(|_| self.authored_special)
            .map(|native| (native.fittings.as_slice(), native.skill_bundle))
    }
    pub fn sale_supported(&self) -> bool {
        self.choice_rewards().is_ok_and(|rewards| !rewards.is_empty())
    }

    /// Complete native custom catalogue; an empty list is not a choice crate.
    pub fn choices(&self) -> Result<Vec<Choice>, Unavailable> {
        Ok(self.choice_rewards()?.iter().map(|reward| Choice {
            type_id: reward.type_id, quantity: reward.quantity, soulbound: reward.soulbound,
        }).collect())
    }

    fn choice_rewards(&self) -> Result<&[native::NativeReward], Unavailable> {
        if let Some(reason) = self.unavailable { return Err(reason); }
        let Some(native) = &self.native else { return Ok(&[]); };
        if native.ambiguous { return Err(Unavailable::Ambiguous); }
        if (native.reference_count > 0 && !self.authored_special) || native.race_based { return Err(Unavailable::Metadata); }
        if native.custom.windows(2).any(|pair| pair[0].type_id == pair[1].type_id) {
            return Err(Unavailable::Ambiguous);
        }
        Ok(&native.custom)
    }
    /// Authoritative ordinary opening results, never a preview candidate pool.
    pub fn ordinary_rewards(&self) -> Result<Vec<Choice>, Unavailable> {
        if let Some(reason) = self.unavailable { return Err(reason); }
        if let Some(native) = &self.native {
            if self.authored_special {
                return Ok(native.ordinary.iter().map(|reward| Choice { type_id: reward.type_id, quantity: reward.quantity, soulbound: reward.soulbound }).collect());
            }
            if native.reference_count > 0 || native.race_based { return Err(Unavailable::Metadata); }
            // An explicit authored policy may resolve conflicting native rows,
            // but only a deterministic fixed-all policy can authorize opening.
            if !native.ambiguous {
                if !native.custom.is_empty() { return Err(Unavailable::Metadata); }
                if !native.ordinary.is_empty() {
                    return Ok(native.ordinary.iter().map(|reward| Choice {
                        type_id: reward.type_id, quantity: reward.quantity, soulbound: reward.soulbound,
                    }).collect());
                }
            }
        }
        self.policy.as_ref().and_then(policy::Policy::ordinary_rewards).ok_or(Unavailable::Metadata)
    }


    pub fn preview(&self, custom: bool, race_id: Option<i32>) -> Result<Vec<(i32, i64)>, Unavailable> {
        if let Some(reason) = self.unavailable { return Err(reason); }
        if self.native.as_ref().is_some_and(|native| native.ambiguous) {
            return Ok(if custom { Vec::new() } else {
                self.policy.as_ref().map_or_else(Vec::new, |policy| policy.preview(race_id))
            });
        }
        if let Some(native) = &self.native {
            if self.authored_special { return Ok(native.ordinary.iter().map(|r| (r.type_id, r.quantity)).collect()); }
            let rewards = if custom { &native.custom } else { &native.ordinary };
            if !rewards.is_empty() {
                return Ok(rewards.iter().map(|r| (r.type_id, r.quantity)).collect());
            }
            if custom || !native.custom.is_empty() { return Ok(Vec::new()); }
        } else if custom {
            return Ok(Vec::new());
        }
        Ok(self.policy.as_ref().map_or_else(Vec::new, |p| p.preview(race_id)))
    }
}

#[cfg(test)]
mod tests;
