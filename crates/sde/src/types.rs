//! Immutable inventory type, group and category data loaded at startup from typed `sde` tables.
//! Ship classes project native types' `isisGroupID`, as read by `evetypes.GetShipGroupID`.
//! Dogma attributes mirror `eve/common/script/dogma/baseDogmaLocation.py:1960-1967`.
//! Literal English/Chinese search aliases are attached at startup; other presentation fields are unsupported.
use std::collections::{HashMap, HashSet};
use infinity_core::{consts::{dogma::ATTR_CAPACITY, dogma::ATTR_MASS, dogma::ATTR_RADIUS, dogma::ATTR_VOLUME, dogma::EFFECT_SKILL}};
use crate::rows::types as dao;

pub struct TypeData {
    pub type_id: i32,
    pub group_id: Option<i32>, pub category_id: Option<i32>,
    /// Native ship-tree class; absence is preserved, not inferred from inventory groups.
    pub ship_class: Option<i32>,
    pub name: Option<String>,
    pub lower_name: Option<String>,
    pub mass: Option<f64>, pub capacity: Option<f64>,
    pub volume: Option<f64>, pub radius: Option<f64>,
    pub portion_size: Option<i32>,
    pub base_price: Option<f64>,
    /// Native `metaLevel`, used only when no dogma meta-level attribute is present.
    pub meta_level: Option<i64>,
    pub published: Option<bool>,
    pub market_group_id: Option<i32>,
    pub race_id: Option<i32>,
    pub icon_id: Option<i32>,
    attributes: Vec<(i32, f64)>, effects: Vec<TypeEffect>,
    modifiers: HashMap<i32, Vec<(usize, usize)>>,
    materials: Vec<TypeMaterial>,
}
pub struct TypeEffect {
    pub effect_id: i32,
    pub is_default: bool,
}
pub struct TypeMaterial { pub material_type_id: i32, pub quantity: Option<i64> }
pub struct Group {
    pub category_id: Option<i32>,
    pub name: Option<String>,
    pub lower_name: Option<String>,
}
pub struct Category { pub name: Option<String> }

impl TypeData {
    pub fn attribute(&self, id: i32) -> Option<f64> { self.attributes.binary_search_by_key(&id, |a| a.0).ok().map(|i| self.attributes[i].1) }
    pub fn fit_attribute(&self, id: i32) -> Option<f64> {
        self.attribute(id).or_else(|| match id { ATTR_MASS => self.mass, ATTR_CAPACITY => self.capacity, ATTR_VOLUME => self.volume, ATTR_RADIUS => self.radius, _ => None })
    }
    pub fn effects(&self) -> &[TypeEffect] { &self.effects }
    pub fn modifiers<'a>(&'a self, dogma: &'a super::dogma::Dogma, attr: i32) -> impl Iterator<Item = (&'a super::dogma::Effect, &'a super::dogma::Modifier)> + 'a {
        self.modifiers.get(&attr).into_iter().flatten().map(move |&(effect, modifier)| dogma.indexed_modifier(effect, modifier))
    }
    pub fn materials(&self) -> &[TypeMaterial] { &self.materials }
}
#[derive(Default)]
struct Children { attributes: Vec<(i32, f64)>, effects: Vec<TypeEffect>, materials: Vec<TypeMaterial> }
pub struct Types {
    types: Vec<TypeData>, by_id: HashMap<i32, usize>, groups: HashMap<i32, Group>,
    categories: HashMap<i32, Category>,
    group_types: HashMap<i32, Vec<i32>>, orphans: HashMap<i32, Children>,
    modified_attributes: HashSet<i32>,
    names: Vec<(i64, String)>,
}
impl Types {
    pub fn from_rows(types: Vec<dao::TypeRow>, groups: Vec<dao::GroupRow>, categories: Vec<dao::CategoryRow>, attrs: Vec<dao::AttributeRow>, effects: Vec<dao::EffectRow>, materials: Vec<dao::MaterialRow>) -> Self {
        let mut children: HashMap<i32, Children> = HashMap::new();
        for r in attrs { children.entry(r.type_id).or_default().attributes.push((r.attribute_id, r.value)); }
        for r in effects { children.entry(r.type_id).or_default().effects.push(TypeEffect { effect_id: r.effect_id, is_default: r.is_default }); }
        for r in materials { children.entry(r.type_id).or_default().materials.push(TypeMaterial { material_type_id: r.material_type_id, quantity: r.quantity }); }
        let mut result = Self { types: Vec::with_capacity(types.len()), by_id: HashMap::with_capacity(types.len()), groups: groups.into_iter().map(|r| (r.group_id, Group { category_id: r.category_id, name: r.name, lower_name: r.lower_name })).collect(), categories: categories.into_iter().map(|r| (r.category_id, Category { name: r.name })).collect(), group_types: HashMap::new(), orphans: HashMap::new(), modified_attributes: HashSet::new(), names: Vec::new() };
        for r in types {
            result.by_id.insert(r.type_id, result.types.len());
            if let Some(id) = r.group_id { result.group_types.entry(id).or_default().push(r.type_id); }
            let c = children.remove(&r.type_id).unwrap_or_default();
            result.types.push(TypeData { type_id: r.type_id, group_id: r.group_id, category_id: r.category_id, ship_class: r.ship_class, name: r.name, lower_name: r.lower_name, mass: r.mass, capacity: r.capacity, volume: r.volume, radius: r.radius, portion_size: r.portion_size, base_price: r.base_price, meta_level: r.meta_level, published: r.published, market_group_id: r.market_group_id, race_id: r.race_id, icon_id: r.icon_id, attributes: c.attributes, effects: c.effects, modifiers: HashMap::new(), materials: c.materials });
        }
        result.orphans = children;
        result
    }
    /// Attach localized aliases once at startup; row layouts stay unchanged.
    pub fn with_names(mut self, rows: Vec<crate::rows::map::LocationName>) -> Self {
        self.names = crate::localization::search_names(rows);
        self
    }
    pub fn names(&self) -> impl Iterator<Item = (i64, &str)> {
        self.names.iter().map(|(id, name)| (*id, name.as_str()))
    }
    pub fn index_modifiers(&mut self, dogma: &super::dogma::Dogma) {
        for data in &mut self.types {
            for effect in &data.effects {
                if effect.effect_id == EFFECT_SKILL { continue; }
                for (attr, effect, modifier) in dogma.indexed_modifiers(effect.effect_id) {
                    data.modifiers.entry(attr).or_default().push((effect, modifier));
                    self.modified_attributes.insert(attr);
                }
            }
        }
    }
    /// Whether any indexed type modifier can target this attribute.
    pub fn modifies_attribute(&self, attr: i32) -> bool { self.modified_attributes.contains(&attr) }
    pub fn get(&self, id: i32) -> Option<&TypeData> { self.by_id.get(&id).map(|&i| &self.types[i]) }
    pub fn ship_class(&self, id: i32) -> Option<i32> { self.get(id).and_then(|ty| ty.ship_class) }
    pub fn position(&self, id: i32) -> Option<usize> { self.by_id.get(&id).copied() }
    pub fn at_position(&self, index: usize) -> &TypeData { &self.types[index] }
    pub fn iter(&self) -> impl Iterator<Item = &TypeData> { self.types.iter() }
    pub fn len(&self) -> usize { self.types.len() }
    pub fn group(&self, id: i32) -> Option<&Group> { self.groups.get(&id) }
    pub fn category(&self, id: i32) -> Option<&Category> { self.categories.get(&id) }
    pub fn group_types(&self, id: i32) -> &[i32] { self.group_types.get(&id).map_or(&[], Vec::as_slice) }
    fn raw_attributes(&self, id: i32) -> &[(i32, f64)] { self.get(id).map(|t| t.attributes.as_slice()).or_else(|| self.orphans.get(&id).map(|c| c.attributes.as_slice())).unwrap_or(&[]) }
    pub fn attributes(&self, id: i32) -> impl Iterator<Item = (i32, f64)> + '_ { self.raw_attributes(id).iter().copied() }
    pub fn attribute(&self, id: i32, attribute: i32) -> Option<f64> { let attrs = self.raw_attributes(id); attrs.binary_search_by_key(&attribute, |a| a.0).ok().map(|i| attrs[i].1) }
    pub fn effects(&self, id: i32) -> &[TypeEffect] { self.get(id).map(|t| t.effects()).or_else(|| self.orphans.get(&id).map(|c| c.effects.as_slice())).unwrap_or(&[]) }
    pub fn materials(&self, id: i32) -> &[TypeMaterial] { self.get(id).map(|t| t.materials()).or_else(|| self.orphans.get(&id).map(|c| c.materials.as_slice())).unwrap_or(&[]) }
}

#[cfg(test)]
mod tests;
