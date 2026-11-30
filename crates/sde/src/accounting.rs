//! Validated accounting entry definitions from the native SDE.
//! Mirrors `eve/client/script/ui/services/accountsvc.py`; missing or malformed definitions fail startup.
use std::collections::BTreeMap;
use anyhow::{bail, Result};
use infinity_core::consts::{REF_MARKET_TRANSACTION, REF_MARKET_ESCROW, REF_BROKER_FEE, REF_TRANSACTION_TAX, REF_MARKET_SECURITY_TAX};
use crate::rows::accounting::EntryType;

pub struct Accounting { entries: BTreeMap<i32, EntryType> }
impl Accounting {
    pub fn from_rows(rows: Vec<EntryType>) -> Result<Self> {
        let mut entries = BTreeMap::new();
        for entry in rows {
            if entry.name_id <= 0 { bail!("invalid accounting entry name ID"); }
            if entries.insert(entry.id, entry).is_some() { bail!("duplicate accounting entry type"); }
        }
        for id in [REF_MARKET_TRANSACTION, REF_MARKET_ESCROW, REF_BROKER_FEE, REF_TRANSACTION_TAX, REF_MARKET_SECURITY_TAX] {
            if !entries.contains_key(&id) { bail!("missing accounting entry type {id}"); }
        }
        Ok(Self { entries })
    }
    pub fn iter(&self) -> impl Iterator<Item = &EntryType> { self.entries.values() }
}
#[cfg(test)]
mod tests;
