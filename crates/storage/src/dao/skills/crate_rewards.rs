//! Atomic non-downgrading skill grants for authored crate bundles.
//! The owner supplies validated SDE targets, SP thresholds, character locking,
//! training settlement and notifications; only game.skills is written here.
use crate::{Executor, Error};
use super::training::Skill;

pub async fn grant(ex: &(impl Executor + ?Sized), character: i64, targets: &[(i32, i32, i64)]) -> Result<Vec<Skill>, Error> {
    let mut changed = Vec::new();
    for &(type_id, level, points) in targets {
        if let Some(row) = ex.query_opt("INSERT INTO game.skills (character_id,type_id,level,skill_points) VALUES ($1,$2,$3,$4)
            ON CONFLICT (character_id,type_id) DO UPDATE SET level=GREATEST(game.skills.level,EXCLUDED.level),skill_points=GREATEST(game.skills.skill_points,EXCLUDED.skill_points)
            WHERE game.skills.level<EXCLUDED.level OR game.skills.skill_points<EXCLUDED.skill_points RETURNING type_id,level,skill_points",
            &[&character,&type_id,&level,&points]).await? {
            changed.push(Skill { type_id: row.get("type_id"), level: row.get("level"), skill_points: row.get("skill_points") });
        }
    }
    Ok(changed)
}
