//! Embedded positional-superweapon catalogue input and startup validation adapter.
//! Static parsing, type validation and catalogue queries live in infinity_sde.
use infinity_sde::{super_weapons::SuperWeapons, types::Types};

const CONTENT: &str = include_str!("../../content/super_weapons.json");

pub(crate) fn load(types: &Types) -> anyhow::Result<SuperWeapons> {
    SuperWeapons::load(CONTENT, types)
}

#[cfg(all(test, feature = "tests-sde"))]
mod tests;
