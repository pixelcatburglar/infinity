//! Server-authored synthetic dogma effects built through production row constructors.
use crate::{dogma::Dogma, rows::dogma::{EffectRow, ModifierRow}};
use crate::rows::dogma::AttributeRow;

pub const OVERLOAD_EFFECT: i32 = 900_001;
pub const BONUS_ATTRIBUTE: i32 = 900_002;

fn effect(effect_id: i32) -> EffectRow {
    EffectRow { effect_id, name: None, guid: None, effect_category: None,
        duration_attribute_id: None, fitting_usage_chance_attribute_id: None,
        is_offensive: false, is_assistance: false, disallow_auto_repeat: false,
        electronic_chance: false, propulsion_chance: false, discharge_attribute_id: None,
        range_attribute_id: None, falloff_attribute_id: None, tracking_attribute_id: None,
        resistance_attribute_id: None }
}

fn overload(operation: i32) -> Dogma {
    let mut row = effect(OVERLOAD_EFFECT);
    row.effect_category = Some(5);
    Dogma::from_rows(vec![], vec![row], vec![ModifierRow {
        effect_id: OVERLOAD_EFFECT, func: "ItemModifier".into(), domain: "shipID".into(),
        op: operation, modified: infinity_core::consts::dogma::ATTR_ARMOR_HP,
        modifying: BONUS_ATTRIBUTE, group: None, skill: None,
    }])
}

pub fn overload_fixture() -> Dogma { overload(2) }

pub fn set_overload_operation(dogma: &mut Dogma, operation: i32) {
    *dogma = overload(operation);
}

/// One synthetic fighter effect: its declared operand attributes and modifiers.
#[derive(Clone)]
pub struct FighterEffect {
    pub effect_id: i32,
    pub duration: Option<i32>, pub range: Option<i32>,
    pub falloff: Option<i32>, pub resistance: Option<i32>,
    /// `(modified attribute, modifying attribute, skill type)`.
    pub modifiers: Vec<(i32, i32, Option<i32>)>,
}

pub fn fighter_fixture(attributes: &[(i32, Option<f64>)], effects: &[FighterEffect]) -> Dogma {
    let attributes = attributes.iter().map(|&(attribute_id, default_value)| AttributeRow {
        attribute_id, name: None, default_value, stackable: None, high_is_good: None,
    }).collect();
    let rows = effects.iter().map(|input| {
        let mut row = effect(input.effect_id);
        row.duration_attribute_id = input.duration;
        row.range_attribute_id = input.range;
        row.falloff_attribute_id = input.falloff;
        row.resistance_attribute_id = input.resistance;
        row
    }).collect();
    let modifiers = effects.iter().flat_map(|input| input.modifiers.iter().map(move |&(modified, modifying, skill)| ModifierRow {
        effect_id: input.effect_id, func: "ItemModifier".into(), domain: "itemID".into(),
        op: 0, modified, modifying, group: None, skill,
    })).collect();
    Dogma::from_rows(attributes, rows, modifiers)
}
