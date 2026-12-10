//! Shared SDE prerequisite closure for lawful initial service-test fittings.
//! Reads immutable type attributes and computes matching skill points; it does
//! not mutate production fitting rules or create a second scene fixture.
use infinity_sde::Sde;
use std::collections::BTreeMap;
pub(in crate::services) fn fixture_skills(sde: &Sde, types: &[i32]) -> Option<Vec<(i32, i32, i64)>> {
    use infinity_core::consts::{CATEGORY_SKILL, dogma::{ATTR_REQUIRED_SKILLS, ATTR_REQUIRED_SKILL_LEVELS, ATTR_SKILL_TIME_CONSTANT, MAX_SKILL_LEVEL}};
    let mut pending = types.to_vec();
    let mut levels = BTreeMap::<i32, i32>::new();
    while let Some(ty) = pending.pop() {
        let data = sde.types.get(ty)?;
        for (&skill_attr, &level_attr) in ATTR_REQUIRED_SKILLS.iter().zip(&ATTR_REQUIRED_SKILL_LEVELS) {
            let id = data.attribute(skill_attr).unwrap_or(0.0);
            let level = data.attribute(level_attr).unwrap_or(0.0);
            if id == 0.0 { continue; }
            if !id.is_finite() || id <= 0.0 || id.fract() != 0.0 || id > f64::from(i32::MAX)
                || !level.is_finite() || level.fract() != 0.0 || level < 1.0 || level > f64::from(MAX_SKILL_LEVEL) { return None; }
            let (id, level) = (id as i32, level as i32);
            if sde.types.get(id)?.category_id != Some(CATEGORY_SKILL) { return None; }
            let entry = levels.entry(id).or_default();
            if *entry < level { *entry = level; pending.push(id); }
        }
    }
    levels.into_iter().map(|(id, level)| {
        let rank = sde.types.get(id)?.fit_attribute(ATTR_SKILL_TIME_CONSTANT)?;
        if !rank.is_finite() || rank <= 0.0 { return None; }
        let mut points = 1_i64;
        while infinity_social::skills::formulas::level_from_points(points, rank) < level {
            points = points.checked_mul(2)?;
        }
        Some((id, level, points))
    }).collect()
}
