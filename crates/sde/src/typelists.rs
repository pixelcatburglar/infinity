//! Trade restrictions, direct skill purchase, compressor, weapon and jump-drive
//! target whitelist type lists and mercenary activity gate membership from
//! `sde_native.typelist`. Membership follows `evetypes/__init__.py:GetTypeIDsFromTypeList`.
//! Startup fails if any requested restriction or whitelist list is missing.
use std::collections::{HashMap, HashSet};
use infinity_core::{consts::{dogma::{jump_drive::ATTR_JUMP_TARGET_BEACON_LIST, ATTR_COMPRESSIBLE_ITEMS_TYPE_LIST, ATTR_VALID_TARGET_WHITELIST}, TYPE_LIST_SKILLS_AVAILABLE_FOR_PURCHASE}};
use crate::rows::typelists as dao;
use super::types::Types;

/// inventoryrestrictions/common/checks.py: non-tradable type list.
const NON_TRADABLE_LIST: i64 = 36;
/// inventoryrestrictions/common/checks.py: soulbound type list.
const SOULBOUND_LIST: i64 = 142;
/// evetypes/const.py: type list used by inventory trash restrictions.
const UNTRASHABLE_LIST: i64 = 298;
/// evetypes/const.py: type list used by fitting strip restrictions.
const UNSTRIPPABLE_LIST: i64 = 338;
/// SDE `allowedShipsList` used by mercenary tactical operation acceleration gates.
pub const MERCENARY_ACTIVITY_SHIPS: i64 = 793;
/// abyss/game_mode.py ship lists, proximity restriction and SDE suppressor targets.
const ABYSS_REQUIRED_LISTS: [i64; 5] = [57, 92, 233, 50, 46];
/// Startup lists required by inventory restrictions, purchase and activity gates.
const REQUIRED_LISTS: [i64; 6] = [NON_TRADABLE_LIST, SOULBOUND_LIST, TYPE_LIST_SKILLS_AVAILABLE_FOR_PURCHASE, UNTRASHABLE_LIST, UNSTRIPPABLE_LIST, MERCENARY_ACTIVITY_SHIPS];

pub struct TypeLists(HashMap<i64, dao::TypeList>);

impl TypeLists {
    pub fn requested_ids(types: &Types) -> anyhow::Result<HashSet<i64>> {
        let mut ids = HashSet::from(REQUIRED_LISTS);
        ids.extend(ABYSS_REQUIRED_LISTS);
        for attr in [ATTR_COMPRESSIBLE_ITEMS_TYPE_LIST, ATTR_VALID_TARGET_WHITELIST, ATTR_JUMP_TARGET_BEACON_LIST] {
            for value in types.iter().filter_map(|ty| ty.attribute(attr)) {
                anyhow::ensure!(value.is_finite() && value > 0.0 && value.fract() == 0.0 && value < i64::MAX as f64,
                    "invalid type-list attribute {attr}: {value}");
                ids.insert(value as i64);
            }
        }
        Ok(ids)
    }

    pub fn from_rows(ids: &HashSet<i64>, rows: Vec<dao::TypeList>) -> anyhow::Result<Self> {
        let lists: HashMap<_, _> = rows.into_iter().map(|list| (list.id, list)).collect();
        let mut missing: Vec<_> = ids.iter().filter(|id| !lists.contains_key(id)).copied().collect();
        missing.sort_unstable();
        anyhow::ensure!(missing.is_empty(), "missing requested type-list IDs: {missing:?}");
        Ok(Self(lists))
    }

    /// An exact group-only allowlist; reject mixed include/exclude semantics
    /// rather than silently narrowing a gate when the static list changes.
    pub fn allowed_groups(&self, id: i64) -> anyhow::Result<&[i32]> {
        let list = self.0.get(&id).ok_or_else(|| anyhow::anyhow!("missing type list {id}"))?;
        anyhow::ensure!(!list.included_groups.is_empty() && list.included_types.is_empty()
            && list.included_categories.is_empty() && list.excluded_types.is_empty()
            && list.excluded_groups.is_empty() && list.excluded_categories.is_empty(),
            "type list {id} is not a group-only allowlist");
        Ok(&list.included_groups)
    }

    pub fn contains(&self, list: i64, type_id: i32, group: Option<i32>, category: Option<i32>) -> bool {
        let Some(list) = self.0.get(&list) else { return false };
        let in_category = category.is_some_and(|id| list.included_categories.contains(&id) && !list.excluded_categories.contains(&id));
        let in_group = group.is_some_and(|id| list.included_groups.contains(&id));
        let excluded_group = group.is_some_and(|id| list.excluded_groups.contains(&id));
        ((in_category || in_group) && !excluded_group || list.included_types.contains(&type_id)) && !list.excluded_types.contains(&type_id)
    }

    pub fn is_tradable(&self, type_id: i32, group_id: Option<i32>, category_id: Option<i32>) -> bool {
        ![NON_TRADABLE_LIST, SOULBOUND_LIST].into_iter().any(|list| self.contains(list, type_id, group_id, category_id))
    }
    pub fn is_untrashable(&self, type_id: i32, group_id: i32, category_id: i32) -> bool {
        self.contains(UNTRASHABLE_LIST, type_id, Some(group_id), Some(category_id))
    }
    /// evetypes/const.py `TYPE_LIST_CANNOT_BE_UNFITTED`: types StripFitting and
    /// module unfit must refuse before any mutation.
    pub fn is_unstrippable(&self, type_id: i32, group_id: i32, category_id: i32) -> bool {
        self.contains(UNSTRIPPABLE_LIST, type_id, Some(group_id), Some(category_id))
    }
}

#[cfg(test)] mod tests;
