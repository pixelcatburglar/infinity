//! Explicit catalogue input for static test models; no runtime or embedded server data.
use crate::super_weapons::SuperWeapons;

pub fn empty(content: &str) -> SuperWeapons {
    SuperWeapons::parse(content).expect("valid supplied superweapon catalogue")
}
