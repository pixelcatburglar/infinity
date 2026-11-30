//! Shared real-character anchoring skill setup for ship consumer scenarios.
use crate::services::drones::tests::fixture::Fixture;

/// Seed the published type's required skill levels on a real character.
pub(super) async fn grant_required_skills(fixture: &Fixture, type_id: i32) {
    use infinity_core::consts::dogma::{ATTR_REQUIRED_SKILLS, ATTR_REQUIRED_SKILL_LEVELS};
    let Some(ty) = fixture.sde.types.get(type_id) else { return };
    for (&skill_attr, level_attr) in ATTR_REQUIRED_SKILLS.iter().zip(ATTR_REQUIRED_SKILL_LEVELS) {
        let (Some(skill), Some(level)) = (ty.attribute(skill_attr), ty.attribute(level_attr)) else { continue };
        if skill <= 0.0 || level <= 0.0 { continue; }
        let (skill, level) = (skill as i32, level as i32);
        fixture.db.execute(
            "INSERT INTO game.skills (character_id, type_id, level, skill_points) VALUES ($1,$2,$3,0) ON CONFLICT (character_id, type_id) DO NOTHING",
            &[&fixture.owner, &skill, &level],
        ).await.unwrap();
    }
}
