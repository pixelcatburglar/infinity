//! Concurrent startup loading of character creation and NPC identity rows.
//! No direct client mirror; static indexes belong to `infinity_sde::characters`.
//! Only the existing race, bloodline, NPC and school projections are loaded.

use {infinity_storage::dao, crate::db::Db};
use infinity_sde::characters::Characters;

pub(super) async fn load(db: &Db) -> anyhow::Result<Characters> {
    let (races, skills, bloodlines, npc_characters, schools) = tokio::try_join!(
        dao::sde::characters::races(db), dao::sde::characters::starting_skills(db),
        dao::sde::characters::bloodlines(db), dao::sde::characters::npc_characters(db),
        dao::sde::characters::schools(db),
    )?;
    Ok(Characters::from_rows(races, skills, bloodlines, npc_characters, schools))
}
