//! Startup Alpha caps from sde_native.clonegrades for clonegrade/storage.py.
//! Validates the admitted native race families against typed skills once.
//! Effective subscription state and runtime effects belong to consumers.
use crate::db::Db;
use infinity_core::consts::CATEGORY_SKILL;
use infinity_sde::{clone_grades::{CloneGrades, ALPHA_RACES}, types::Types};

/// Skills per Alpha race in the admitted native clonegrades catalogue version.
const NATIVE_SKILLS_PER_RACE: usize = 175;

pub(super) async fn load(db: &Db, types: &Types) -> anyhow::Result<CloneGrades> {
    let grades = CloneGrades::from_rows(infinity_storage::dao::sde::clone_grades::load(db).await?,
        |id| types.get(id).is_some_and(|ty| ty.category_id == Some(CATEGORY_SKILL)))?;
    anyhow::ensure!(ALPHA_RACES.into_iter().all(|race| grades.skill_count(race) == NATIVE_SKILLS_PER_RACE), "unexpected Alpha clone skill catalogue size");
    Ok(grades)
}
