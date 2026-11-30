//! Immutable industry blueprint activities and station services from typed SDE rows.
//! Consumers mirror `eve/client/script/industry`; unsupported activities are not loaded.
//! Native blueprint and station-operation tables are deliberately not used.

use std::collections::HashMap;
use crate::rows::industry::{Head, Part, Operation};

/// Activity IDs from the client `industry.const`.
pub const MANUFACTURING: i32 = 1;
pub const RESEARCH_TIME: i32 = 3;
pub const RESEARCH_MATERIAL: i32 = 4;
pub const COPYING: i32 = 5;
pub const INVENTION: i32 = 8;

pub struct Activity {
    pub time: f64,
    pub materials: Vec<(i32, i64)>,
    pub products: Vec<(i32, i64, f64)>,
    pub skills: Vec<(i32, i32)>,
    pub max_production_limit: i32,
}

pub struct Industry {
    activities: HashMap<(i32, i32), Activity>,
    operations: HashMap<i64, Vec<i32>>,
}

impl Industry {
    pub fn from_rows(heads: Vec<Head>, parts: Vec<Part>, operations: Vec<Operation>) -> Self {
        let mut activities: HashMap<_, _> = heads.into_iter().map(|row| ((row.blueprint, row.activity), Activity {
            time: row.time.unwrap_or(0.0), max_production_limit: row.max_production_limit,
            materials: Vec::new(), products: Vec::new(), skills: Vec::new(),
        })).collect();
        for row in parts {
            if let Some(activity) = activities.get_mut(&(row.blueprint, row.activity)) {
                match row.part.as_str() {
                    "materials" => activity.materials.push((row.type_id, row.quantity)),
                    "products" => activity.products.push((row.type_id, row.quantity, row.probability)),
                    "skills" => activity.skills.push((row.type_id, row.level)),
                    _ => unreachable!(),
                }
            }
        }
        Self { activities, operations: operations.into_iter().map(|r| (r.operation_id, r.services)).collect() }
    }

    pub fn activity(&self, blueprint: i32, activity: i32) -> Option<&Activity> {
        self.activities.get(&(blueprint, activity))
    }

    /// `cfg.blueprints` `MANUFACTURING` products and their build times, for a
    /// startup product-to-build-time reverse index; mirrors
    /// `repairableShip/common/methods.py:GetBlueprintBuildTime` inputs.
    pub fn manufacturing_products(&self) -> impl Iterator<Item = (i32, f64)> + '_ {
        self.activities.iter()
            .filter(|((_, activity), _)| *activity == MANUFACTURING)
            .flat_map(|(_, activity)| activity.products.iter().map(move |&(type_id, _, _)| (type_id, activity.time)))
    }

    pub fn has_service(&self, operation: Option<i64>, service: i32) -> bool {
        operation.and_then(|id| self.operations.get(&id)).is_some_and(|ids| ids.contains(&service))
    }
}
