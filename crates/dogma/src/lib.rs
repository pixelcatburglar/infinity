//! Pure dogma evaluation over SDE data and explicitly supplied primitive nodes.
//! Mirrors dogma/const.py, dogma/effects/modifiers.py and stackingNurfedAttribute.py.
//! No database, actor, character policy, projection lifecycle or wire representation lives here.
//! Source topology keeps a sorted non-skill index and projected-effect count;
//! node publication updates both independently of passive and runtime ordering.

mod evaluator;
pub mod runtime;
pub mod reactive_armor;
pub mod system;
use runtime::RuntimeModifierSource;
use infinity_core::consts::{dogma::ATTR_MASS, CATEGORY_MODULE, CATEGORY_SHIP, CATEGORY_SUBSYSTEM};
use infinity_sde::{dogma::{Attribute, Modifier}, types::TypeData, Sde};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use infinity_core::consts::{dogma::ATTR_AGILITY, dogma::ATTR_SKILL_LEVEL, CATEGORY_DRONE, DRONE_FALLBACK_AGILITY, DRONE_FALLBACK_MASS};

/// SDE dogma effect category: passive.
pub const EFFECT_CATEGORY_PASSIVE: i32 = 0;
/// Percentage points per whole multiplier.
pub const PERCENT_SCALE: f64 = 100.0;
/// SDE modifier skillTypeID sentinel selecting the source item's type.
const MODIFIER_SOURCE_ITEM_TYPE: i32 = -1;


/// An item in the fit.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum Key {
    Char,
    Ship,
    Module(i64),
    Charge(i64),
    Skill(i32),
    Implant(i64),
    Booster(i64),
    Drone(i64),
    Projected(i64),
}

/// Modifier sources admitted by a scoped evaluation. `All` is the ordinary
/// effective value. `Modules` (category Module sources) and `Hull` (the ship
/// and category Subsystem sources) mirror the two origins the client's probe
/// scanner breakdown attributes separately
/// (probescanning/scanBonusController.py GetBonusFromModulesToNurfedAttribute,
/// GetBonusFromShip, GetBonusFromSubsystems).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SourceScope { All, Modules, Hull }

/// Whether `scope` counts `source` of category `category`.
fn scope_admits(scope: SourceScope, source: Key, category: Option<i32>) -> bool {
    match scope {
        SourceScope::All => true,
        SourceScope::Modules => matches!(source, Key::Module(_)) && category == Some(CATEGORY_MODULE),
        SourceScope::Hull => source == Key::Ship || (matches!(source, Key::Module(_)) && category == Some(CATEGORY_SUBSYSTEM)),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Location { Ship, Char, Space }

#[derive(Clone)]
pub struct Node {
    pub type_id: i32,
    // Positions remain stable in the immutable types owned by the retained Arc<Sde>.
    pub data_position: Option<usize>,
    pub location: Location,
    pub online: bool,
    pub active: bool,
    pub overloaded: bool,
    pub projected_effect: Option<i32>,
    pub projection_resistance_attribute: Option<i32>,
    pub receiver: Option<Key>,
    pub charge_type: Option<i32>,
    pub level: Option<i32>,
    pub overrides: Vec<(i32, f64)>,
    pub cargo_unlimited: bool,
    pub charge_values: Vec<(i32, f64)>,
}

fn physical_base(category: Option<i32>, attr: i32, value: Option<f64>) -> Option<f64> {
    if category == Some(CATEGORY_DRONE) && !value.is_some_and(|v| v > 0.0) {
        match attr {
            ATTR_MASS => return Some(DRONE_FALLBACK_MASS),
            ATTR_AGILITY => return Some(DRONE_FALLBACK_AGILITY),
            _ => {}
        }
    }
    value
}

pub fn base_attribute(data: Option<&TypeData>, meta: Option<&Attribute>, attr: i32) -> f64 {
    physical_base(data.and_then(|t| t.category_id), attr, data.and_then(|t| t.fit_attribute(attr)))
        .unwrap_or_else(|| meta.and_then(|m| m.default_value).unwrap_or(0.0))
}

impl Node {
    fn base(&self, data: Option<&TypeData>, meta: Option<&Attribute>, attr: i32) -> f64 {
        if attr == ATTR_SKILL_LEVEL {
            if let Some(level) = self.level { return level as f64; }
        }
        if let Ok(index) = self.overrides.binary_search_by_key(&attr, |entry| entry.0) {
            return self.overrides[index].1;
        }
        base_attribute(data, meta, attr)
    }
    fn charge_base(&self, data: Option<&TypeData>, meta: Option<&Attribute>, attr: i32) -> f64 {
        self.charge_values.binary_search_by_key(&attr, |entry| entry.0)
            .map(|index| self.charge_values[index].1)
            .unwrap_or_else(|_| base_attribute(data, meta, attr))
    }
}

/// Numeric evaluator state shared by cold construction and resident field patches.
pub struct Evaluator {
    nodes: HashMap<Key, Node>,
    non_skill_sources: Vec<Key>,
    projected_effect_count: usize,
    pub passive_modifiers: Vec<(Key, i32, usize)>,
    pub selected_effects: HashMap<i64, Vec<i32>>,
    pub passive_by_attribute: HashMap<i32, Vec<usize>>,
    pub sde: Arc<Sde>,
    pub memo: Mutex<HashMap<(Key, i32), f64>>,
    pub ship_id: Option<i64>,
    pub runtime_sources: Vec<RuntimeModifierSource>,
    system_modifiers: Arc<[system::SystemModifier]>,
    system_overheat_strength: f64,
    system_warp_speed_bonus: f64,
    reactive_armor: Option<reactive_armor::ReactiveArmorOverride>,
}

impl Evaluator {
    /// Consume primitive nodes assembled by the owning runtime boundary.
    pub fn new(sde: Arc<Sde>, nodes: HashMap<Key, Node>, ship_id: Option<i64>) -> Self {
        let mut non_skill_sources: Vec<_> = nodes.keys().copied().filter(|key| !matches!(key, Key::Skill(_))).collect();
        non_skill_sources.sort_unstable();
        let projected_effect_count = nodes.values().filter(|node| node.projected_effect.is_some()).count();
        Self { nodes, non_skill_sources, projected_effect_count, sde, ship_id, selected_effects: HashMap::new(), passive_modifiers: Vec::new(),
            passive_by_attribute: HashMap::new(), memo: Mutex::new(HashMap::new()),
            runtime_sources: Vec::new(), reactive_armor: None,
            system_modifiers: Arc::from([]), system_overheat_strength: 1.0, system_warp_speed_bonus: 0.0 }
    }
    pub fn sde(&self) -> &Sde { &self.sde }

    pub fn nodes(&self) -> &HashMap<Key, Node> { &self.nodes }

    /// Publish a source replacement with its modifier-selection facts.
    pub fn insert_node(&mut self, key: Key, node: Node) -> Option<Node> {
        self.projected_effect_count += usize::from(node.projected_effect.is_some());
        let old = self.nodes.insert(key, node);
        if let Some(old) = &old {
            self.projected_effect_count -= usize::from(old.projected_effect.is_some());
        } else if !matches!(key, Key::Skill(_)) {
            let index = self.non_skill_sources.binary_search(&key).unwrap_err();
            self.non_skill_sources.insert(index, key);
        }
        infinity_core::poison::lock_or_exit(self.memo.get_mut()).clear();
        old
    }

    pub fn remove_node(&mut self, key: &Key) -> Option<Node> {
        let old = self.nodes.remove(key)?;
        self.projected_effect_count -= usize::from(old.projected_effect.is_some());
        if !matches!(key, Key::Skill(_)) {
            let index = self.non_skill_sources.binary_search(key).unwrap();
            self.non_skill_sources.remove(index);
        }
        infinity_core::poison::lock_or_exit(self.memo.get_mut()).clear();
        Some(old)
    }

    pub fn retain_nodes(&mut self, mut keep: impl FnMut(&Key, &Node) -> bool) {
        self.nodes.retain(|key, node| {
            if keep(key, node) { return true; }
            self.projected_effect_count -= usize::from(node.projected_effect.is_some());
            false
        });
        self.non_skill_sources.retain(|key| self.nodes.contains_key(key));
        infinity_core::poison::lock_or_exit(self.memo.get_mut()).clear();
    }

    /// Attribute-only edits do not rebuild or sort the source index.
    pub fn edit_node<R>(&mut self, key: &Key, edit: impl FnOnce(&mut Node) -> R) -> Option<R> {
        let node = self.nodes.get_mut(key)?;
        let projected = node.projected_effect.is_some();
        let result = edit(node);
        self.projected_effect_count = self.projected_effect_count - usize::from(projected)
            + usize::from(node.projected_effect.is_some());
        infinity_core::poison::lock_or_exit(self.memo.get_mut()).clear();
        Some(result)
    }

    /// Return the cached fitting state without reloading dogma data.
    pub fn module_state(&self, item: i64) -> Option<(bool, bool)> {
        self.nodes.get(&Key::Module(item)).map(|node| (node.online, node.active))
    }

    /// Fitted module nodes as (item id, type id) pairs without copying the fit.
    pub fn fitted_modules(&self) -> impl Iterator<Item = (i64, i32)> + '_ {
        self.nodes.iter().filter_map(|(key, node)| match key {
            Key::Module(item) => Some((*item, node.type_id)),
            _ => None,
        })
    }
    /// Replace or add an owned drone, invalidating values that depended on its old state.
    pub fn include_drone(&mut self, id: i64, type_id: i32, mut overrides: Vec<(i32, f64)>) {
        overrides.sort_by_key(|v| v.0);
        self.insert_node(Key::Drone(id), Node {
            type_id, data_position: self.sde.types.position(type_id),
            location: Location::Space, online: true, active: false, overloaded: false,
            projected_effect: None, projection_resistance_attribute: None, receiver: None, charge_type: None, level: None, overrides, cargo_unlimited: false, charge_values: Vec::new(),
        });
    }

    /// Change a prospective module state and invalidate all dependent values.
    pub fn set_module_online(&mut self, item: i64, online: bool) -> bool {
        let Some(node) = self.nodes.get_mut(&Key::Module(item)) else { return false };
        if node.online != online {
            node.online = online;
            if !online { node.active = false; node.overloaded = false; }
            infinity_core::poison::lock_or_exit(self.memo.get_mut()).clear();
        }
        if !online { self.clear_reactive_armor(item); }
        true
    }
    /// Change a prospective module active flag and invalidate dependent
    /// values; returns whether the bit actually changed.
    pub fn set_module_active(&mut self, item: i64, active: bool) -> bool {
        let Some(node) = self.nodes.get_mut(&Key::Module(item)) else { return false };
        if node.active == active { return false; }
        node.active = active;
        infinity_core::poison::lock_or_exit(self.memo.get_mut()).clear();
        if !active { self.clear_reactive_armor(item); }
        true
    }

    pub fn set_module_overloaded(&mut self, item: i64, overloaded: bool) -> bool {
        let Some(node) = self.nodes.get_mut(&Key::Module(item)) else { return false };
        if node.overloaded != overloaded {
            node.overloaded = overloaded;
            infinity_core::poison::lock_or_exit(self.memo.get_mut()).clear();
        }
        true
    }
    /// Visit passive skill and active brain-item modifiers in stable order.
    pub fn brain_modifiers(&self, mut visit: impl FnMut(Key, &Modifier)) {
        self.visit_passive_modifiers(0..self.passive_modifiers.len(), &mut visit);
        let mut keys: Vec<_> = self.nodes.keys().copied().filter(|k| matches!(k, Key::Implant(_) | Key::Booster(_))).collect();
        keys.sort_unstable();
        for key in keys {
            let node = &self.nodes[&key];
            if let Some(data) = node.data_position.map(|i| self.sde.types.at_position(i)) {
                for entry in data.effects() {
                    if let Some(effect) = self.sde.dogma.effect(entry.effect_id) {
                        if effect.effect_category.unwrap_or(0) == EFFECT_CATEGORY_PASSIVE && chance_enabled(&self.selected_effects, key, data, effect) {
                            for modifier in effect.modifiers() { visit(key, modifier); }
                        }
                    }
                }
            }
        }
    }

    pub fn source_type(&self, source: Key) -> Option<i32> {
        self.nodes.get(&source).map(|node| node.type_id)
    }

    fn visit_passive_modifiers(&self, indices: impl IntoIterator<Item = usize>, mut visit: impl FnMut(Key, &Modifier)) {
        for index in indices {
            let (source, effect_id, position) = self.passive_modifiers[index];
            let modifier = &self.sde.dogma.effect(effect_id).expect("indexed skill effect").modifiers()[position];
            visit(source, modifier);
        }
    }

    pub fn required_skill(&self, source: Key, skill: Option<i32>) -> Option<i32> {
        match skill {
            Some(MODIFIER_SOURCE_ITEM_TYPE) | None => self.nodes.get(&source).map(|n| n.type_id),
            value => value,
        }
    }
    pub fn overrides(&self, key: Key) -> &[(i32, f64)] {
        self.nodes.get(&key).map_or(&[], |node| node.overrides.as_slice())
    }

    pub fn type_has_attribute(&self, key: Key, attr: i32) -> bool {
        self.nodes.get(&key).and_then(|node| node.data_position)
            .is_some_and(|position| attr == infinity_core::consts::dogma::ATTR_CAPACITY || self.sde.types.at_position(position).attribute(attr).is_some())
    }


    pub fn base(&self, key: Key, attr: i32) -> f64 {
        let Some(node) = self.nodes.get(&key) else { return 0.0 };
        node.base(node.data_position.map(|i| self.sde.types.at_position(i)), self.sde.dogma.attribute(attr), attr)
    }
}

/// Whether a source's selected chance effects admit this modifier effect.
pub fn chance_enabled(selected: &HashMap<i64, Vec<i32>>, source: Key, data: &TypeData, effect: &infinity_sde::dogma::Effect) -> bool {
    if !effect.fitting_usage_chance_attribute_id.is_some_and(|id| data.attribute(id).is_some()) { return true; }
    match source {
        Key::Booster(id) => selected.get(&id).is_some_and(|ids| ids.binary_search(&effect.effect_id).is_ok()),
        Key::Skill(_) | Key::Implant(_) => false,
        _ => true,
    }
}

/// Apply dogma operations in order: PreAssign, PreMul, PreDiv, ModAdd, ModSub, PostMul,
/// PostDiv, PostPercent, PostAssign; penalized multipliers diminish (1 + (m-1)e^-(i/2.67)^2).
pub fn apply(base: f64, mods: &[(i32, f64, bool)]) -> f64 {
    if mods.is_empty() { return base; }
    let mut v = base;
    let of = |op: i32| mods.iter().filter(move |m| m.0 == op);
    if let Some(m) = of(infinity_core::consts::dogma::operations::OP_PRE_ASSIGN).last() {
        v = m.1;
    }
    v = multiply(v, of(infinity_core::consts::dogma::operations::OP_PRE_MUL).map(|m| (m.1, m.2)));
    v = multiply(v, of(infinity_core::consts::dogma::operations::OP_PRE_DIV).filter(|m| m.1 != 0.0).map(|m| (1.0 / m.1, m.2)));
    v += of(infinity_core::consts::dogma::operations::OP_MOD_ADD).map(|m| m.1).sum::<f64>();
    v -= of(infinity_core::consts::dogma::operations::OP_MOD_SUB).map(|m| m.1).sum::<f64>();
    v = multiply(v, of(infinity_core::consts::dogma::operations::OP_POST_MUL).map(|m| (m.1, m.2)));
    v = multiply(v, of(infinity_core::consts::dogma::operations::OP_POST_DIV).filter(|m| m.1 != 0.0).map(|m| (1.0 / m.1, m.2)));
    v = multiply(v, of(infinity_core::consts::dogma::operations::OP_POST_PERCENT).map(|m| (1.0 + m.1 / PERCENT_SCALE, m.2)));
    v = multiply(v, of(infinity_core::consts::dogma::operations::OP_POST_PERCENT_UNNERFED).map(|m| (1.0 + m.1 / PERCENT_SCALE, false)));
    if let Some(m) = of(infinity_core::consts::dogma::operations::OP_POST_ASSIGN).last() {
        v = m.1;
    }
    v
}

fn multiply(mut out: f64, factors: impl Iterator<Item = (f64, bool)> + Clone) -> f64 {
    let mut up = [0.0; STACKING_LIMIT];
    let mut down = [0.0; STACKING_LIMIT];
    let (mut up_len, mut down_len) = (0, 0);
    // NaNs compare equal to every factor in the original stable sort. Keep that
    // exact full-list ordering only for this non-total-order case.
    let mut unordered = factors.clone().any(|(f, penalized)| penalized && f.is_nan())
        .then(Vec::new);
    for (f, penalized) in factors {
        if !penalized { out *= f; }
        else if f >= 1.0 { strongest(&mut up, &mut up_len, f, true); }
        else if let Some(list) = unordered.as_mut() { list.push(f); }
        else { strongest(&mut down, &mut down_len, f, false); }
    }
    if let Some(list) = unordered.as_mut() {
        list.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    }
    let penalties = unordered.as_ref().map_or(&down[..down_len], |list| &list[..list.len().min(STACKING_LIMIT)]);
    for list in [&up[..up_len], penalties] {
        for (i, &f) in list.iter().enumerate() {
            out *= 1.0 + (f - 1.0) * (-((i as f64) / STACKING_PENALTY_DIVISOR).powi(STACKING_PENALTY_EXPONENT)).exp();
        }
    }
    out
}

fn strongest(list: &mut [f64; STACKING_LIMIT], len: &mut usize, factor: f64, descending: bool) {
    let index = list[..*len].iter().position(|&old|
        if descending { factor > old } else { factor < old }).unwrap_or(*len);
    if index == STACKING_LIMIT { return; }
    let end = (*len).min(STACKING_LIMIT - 1);
    list.copy_within(index..end, index + 1);
    list[index] = factor;
    *len = (*len + 1).min(STACKING_LIMIT);
}



/// Scale projected operands around their operation-specific neutral value.
pub fn scaled(value: f64, op: i32, strength: f64) -> f64 {
    use infinity_core::consts::dogma::operations::{OP_PRE_MUL, OP_PRE_DIV, OP_POST_MUL, OP_POST_DIV};
    match op {
        OP_PRE_MUL | OP_PRE_DIV | OP_POST_MUL | OP_POST_DIV => 1.0 + (value - 1.0) * strength,
        _ => value * strength,
    }
}

/// Client dogma/attributes/stackingNurfedAttribute.py uses eight stacking denominators.
const STACKING_LIMIT: usize = 8;

/// Dogma stacking penalty curve divisor, used by the server fitting formula.
const STACKING_PENALTY_DIVISOR: f64 = 2.67;

/// Server dogma stacking penalty curve squares the normalized modifier index.
const STACKING_PENALTY_EXPONENT: i32 = 2;
