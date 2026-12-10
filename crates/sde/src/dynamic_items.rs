//! Startup ordinary and fusion mutaplasmid rules from native `dynamicitemattributes`.
//! The client loads static data through `dynamicitemattributes/loader.py` and uses
//! `eve/client/script/dogma/dynamicItemSvc.py`. No client mutation algorithm is mirrored here.
//! Malformed rows and references absent from loaded SDE are unavailable.
//! Attribute polarity uses the explicit mutator flag, then the original dogma flag.
use std::collections::{BTreeMap, HashMap, HashSet};

use serde_json::Value;
use crate::rows::dynamic_items::DynamicItemRow;
use super::{dogma::Dogma, types::Types};

pub struct AttributeRange {
    pub min: f64,
    pub max: f64,
    pub can_ensure_good: bool,
    pub high_is_good: bool,
}

pub struct Mutation {
    pub mappings: BTreeMap<i32, i32>,
    pub attributes: BTreeMap<i32, AttributeRange>,
    pub renew_quantity: i64,
    pub input_item_types: Vec<i32>,
    pub input_item_meta_level_sum: i64,
    pub can_ensure_good_attribute_count: i64,
    pub good_mutator_skill_type_id: Option<i32>,
    pub bad_mutator_skill_type_id: Option<i32>,
}

impl Mutation {
    pub fn result_type(&self, source: i32) -> Option<i32> { self.mappings.get(&source).copied() }
    pub fn is_fusion(&self) -> bool {
        !self.input_item_types.is_empty() || self.input_item_meta_level_sum != 0
            || self.can_ensure_good_attribute_count != 0
            || self.good_mutator_skill_type_id.is_some() || self.bad_mutator_skill_type_id.is_some()
    }
}

pub struct DynamicItems(HashMap<i32, Mutation>);

#[derive(Debug, PartialEq, Eq)]
enum Exclusion { Malformed }

fn positive_id(value: &Value) -> Option<i32> {
    value.as_i64().and_then(|n| i32::try_from(n).ok()).filter(|&n| n > 0)
}

fn flag(value: &Value) -> Option<bool> {
    value.as_bool().or_else(|| match value.as_i64() { Some(0) => Some(false), Some(1) => Some(true), _ => None })
}

fn parse_row(key: Option<&str>, data: &str, polarity: impl Fn(i32) -> Option<bool>) -> Result<(i32, Mutation), Exclusion> {
    let bad = || Exclusion::Malformed;
    let value: Value = serde_json::from_str(data).map_err(|_| bad())?;
    let object = value.as_object().ok_or_else(bad)?;
    let mutator = object.get("_key").and_then(positive_id).ok_or_else(bad)?;
    if key.and_then(|k| k.parse::<i32>().ok()) != Some(mutator) { return Err(bad()); }

    let mut input_item_types = Vec::new();
    if let Some(input) = object.get("inputItemTypes") {
        for value in input.as_array().ok_or_else(bad)? {
            input_item_types.push(positive_id(value).ok_or_else(bad)?);
        }
    }
    let quantity = |name: &str, default: i64| -> Result<i64, Exclusion> {
        object.get(name).map_or(Ok(default), |value| value.as_i64().filter(|&n| n >= 0).ok_or_else(bad))
    };
    let skill = |name: &str| -> Result<Option<i32>, Exclusion> {
        match quantity(name, 0)? {
            0 => Ok(None),
            id => Ok(Some(i32::try_from(id).map_err(|_| bad())?)),
        }
    };
    let renew_quantity = quantity("renewQuantity", 0)?;
    let input_item_meta_level_sum = quantity("inputItemMetaLevelSum", 0)?;
    let can_ensure_good_attribute_count = quantity("canEnsureGoodAttributeCount", 0)?;
    let good_mutator_skill_type_id = skill("goodMutatorSkillTypeID")?;
    let bad_mutator_skill_type_id = skill("badMutatorSkillTypeID")?;

    let mut attributes = BTreeMap::new();
    for (key, value) in object.get("attributeIDs").and_then(Value::as_object).ok_or_else(bad)? {
        let id = key.parse::<i32>().ok().filter(|&id| id > 0).ok_or_else(bad)?;
        let range = value.as_object().ok_or_else(bad)?;
        if let Some(nested) = range.get("_key") {
            if positive_id(nested) != Some(id) { return Err(bad()); }
        }
        let min = range.get("min").and_then(Value::as_f64).filter(|n| n.is_finite() && *n > 0.0).ok_or_else(bad)?;
        let max = range.get("max").and_then(Value::as_f64).filter(|n| n.is_finite() && *n > 0.0).ok_or_else(bad)?;
        // Keep the authored endpoint order, including inverted low-is-good ranges.
        let high_is_good = match range.get("highIsGood") {
            Some(value) => flag(value).ok_or_else(bad)?,
            None => polarity(id).ok_or_else(bad)?,
        };
        let can_ensure_good = range.get("canEnsureGood").map(flag).unwrap_or(Some(false)).ok_or_else(bad)?;
        if attributes.insert(id, AttributeRange { min, max, can_ensure_good, high_is_good }).is_some() { return Err(bad()); }
    }
    if attributes.is_empty() { return Err(bad()); }

    let mut mappings = BTreeMap::new();
    for mapping in object.get("inputOutputMapping").and_then(Value::as_array).ok_or_else(bad)? {
        let mapping = mapping.as_object().ok_or_else(bad)?;
        let result = mapping.get("resultingType").and_then(positive_id).ok_or_else(bad)?;
        let sources = mapping.get("applicableTypes").and_then(Value::as_array).ok_or_else(bad)?;
        if sources.is_empty() { return Err(bad()); }
        for source in sources {
            let source = positive_id(source).ok_or_else(bad)?;
            if mappings.insert(source, result).is_some() { return Err(bad()); }
        }
    }
    if mappings.is_empty() { return Err(bad()); }
    Ok((mutator, Mutation { mappings, attributes, renew_quantity, input_item_types,
        input_item_meta_level_sum, can_ensure_good_attribute_count,
        good_mutator_skill_type_id, bad_mutator_skill_type_id }))
}

impl DynamicItems {
    pub fn from_rows(rows: Vec<DynamicItemRow>, types: &Types, dogma: &Dogma) -> Self {
        Self::index(rows, |id| types.get(id).is_some(), |id| dogma.attribute(id).is_some(),
            |id| dogma.attribute(id).and_then(|attribute| attribute.high_is_good))
    }

    fn index(rows: Vec<DynamicItemRow>, has_type: impl Fn(i32) -> bool, has_attribute: impl Fn(i32) -> bool, polarity: impl Fn(i32) -> Option<bool>) -> Self {
        let mut items = HashMap::new();
        let mut duplicates = HashSet::new();
        let (mut loaded, mut excluded_malformed) = (0, 0);
        for row in rows {
            match parse_row(row.key.as_deref(), &row.data, &polarity) {
                Ok((id, mutation)) if has_type(id)
                    && mutation.mappings.iter().all(|(&source, &result)| has_type(source) && has_type(result))
                    && mutation.attributes.keys().all(|&id| has_attribute(id))
                    && mutation.input_item_types.iter().all(|&id| has_type(id))
                    && mutation.good_mutator_skill_type_id.into_iter().chain(mutation.bad_mutator_skill_type_id).all(&has_type) => {
                        if duplicates.contains(&id) { excluded_malformed += 1; }
                        else if items.remove(&id).is_some() {
                            duplicates.insert(id);
                            loaded -= 1;
                            excluded_malformed += 2;
                        } else {
                            items.insert(id, mutation);
                            loaded += 1;
                        }
                    }
                _ => excluded_malformed += 1,
            }
        }
        tracing::info!(target: "infinity_server::sde::dynamic_items", loaded, excluded_malformed, "dynamic item definitions loaded");
        Self(items)
    }

    pub fn get(&self, mutator: i32) -> Option<&Mutation> { self.0.get(&mutator) }
}

#[cfg(test)]
mod tests;
