//! Bound StripFitting/FitFitting tests: the real `invInventory` dispatch path.
//! Database cases run against a dedicated SDE database and own their rows.
//! Both operations use the shared fixture in `inv_inventory::tests`, the
//! existing bound-inventory test home.

pub(in crate::services) mod apply;
mod parser;
mod strip;
