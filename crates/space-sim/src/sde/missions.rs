//! Concurrent startup loading of mission, research-agent and epic-arc projections.
//! Client journal mirrors and static indexing belong to `infinity_sde::missions`.
//! Runtime mission state is not loaded here.

use {infinity_storage::dao, crate::db::Db};
use infinity_sde::missions::Missions;

pub(super) async fn load(db: &Db) -> anyhow::Result<Missions> {
    let (rows, messages, steps, agents, datacores) = tokio::try_join!(
        dao::sde::missions::missions(db), dao::sde::missions::messages(db), dao::sde::missions::steps(db),
        dao::sde::missions::research::agents(db), dao::sde::missions::research::datacores(db),
    )?;
    let mut missions = Missions::from_rows(rows, messages, steps);
    missions.research = infinity_sde::missions::research::Research::from_rows(agents, datacores);
    Ok(missions)
}
