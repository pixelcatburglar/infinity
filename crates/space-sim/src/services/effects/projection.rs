//! Source-effective values for an explicitly supplied projected dogma effect.
//! Effect identity and attributes come from the activating source; the fit evaluator
//! consumes these snapshots without loading the source ship. Space owns their
//! transient lifetime and removes them when either participant leaves.

#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash, Ord, PartialOrd)]
pub(crate) enum ProjectionSource {
    Module(i64),
    Fighter { squadron: i64, slot: u8 },
    /// One area emitter may affect several receivers and effect domains.
    Area { module: i64, target: i64, effect: i32 },
}

impl ProjectionSource {
    pub(crate) fn item_id(self) -> i64 {
        match self {
            Self::Module(id) => id,
            Self::Fighter { squadron, .. } => squadron,
            Self::Area { module, .. } => module,
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Projection {
    pub source_ship: i64,
    pub kind: super::EffectKind,
    pub until_ms: i64,
    pub source: ProjectionSource,
    pub source_type: i32,
    pub effect_id: i32,
    pub values: Vec<(i32, f64)>,
    pub charge_values: Vec<(i32, f64)>,
    pub charge_type: Option<i32>,
    pub resistance_attribute: Option<i32>,
    pub scramble: Option<crate::space::combat_facts::scramble::ScrambleHandle>,
}
