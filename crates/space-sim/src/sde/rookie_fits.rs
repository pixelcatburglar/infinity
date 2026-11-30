//! Authored rookie-fit startup adapter. Inventory and fitting policies stay server-owned.
use anyhow::Context;
use infinity_core::consts::{FALLBACK_ROOKIE_SHIP, FLAG_DRONE_BAY};
use infinity_sde::{characters::Characters, rookie_fits::RookieFits, types::Types};
use crate::services::{effects::fitting::{rack, RACK_WIDTH}, inventory::holds};
use infinity_service::inventory::is_fitting_flag;
const CONTENT: &str = include_str!("../../content/rookie_fits.json");
pub(super) fn load(types: &Types, characters: &Characters) -> anyhow::Result<RookieFits> {
    RookieFits::parse(CONTENT, |id| types.get(id).map(|ty| (ty.category_id, ty.group_id)),
        |id| rack(types, id),
        |ship, attr| types.get(ship).and_then(|ty| ty.fit_attribute(attr)).unwrap_or(0.0),
        characters.races().filter_map(|race| race.ship_type_id).chain(std::iter::once(FALLBACK_ROOKIE_SHIP)),
        is_fitting_flag, RACK_WIDTH, |category, group, type_id| {
            let hold = holds::descriptor(FLAG_DRONE_BAY).expect("drone bay descriptor");
            holds::accepts_class(hold, category, group, type_id)
        }).context("loading rookie fit catalogue")
}
#[cfg(all(test, feature = "tests-sde"))]
mod tests;
