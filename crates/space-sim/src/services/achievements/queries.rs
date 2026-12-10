//! Typed achievement reads for request_messenger.py, including stable grouped
//! reward pagination. Definitions are memory-only; all state comes from the
//! dynamic DAO. A category UUID is never an achievement read alias.
use crate::db::Db;
use infinity_sde::Sde;
use infinity_content::achievements::ProgressMode;
use infinity_storage::dao::achievements as dao;
use super::{AchievementState, CategoryState, CategoryReachedMilestone, Checklist, Error, Progress, ReachedMilestone, RewardSource, UnclaimedReward, Uuid};

pub(crate) async fn get_achievement(db: &Db, sde: &Sde, character: i64, achievement: Uuid) -> Result<AchievementState, Error> {
    let mode=sde.achievements.achievement(&achievement).ok_or(Error::NotFound)?.mode;
    db.transaction(
        move |tx, _: &mut ()| Box::pin(async move {
            // The same character lock as mutations keeps the state, members
            // and reached milestones in one coherent projection.
            infinity_storage::dao::characters::selection::lock_character(tx,character).await?;
            let state=dao::state(tx,character,&achievement).await?;
            let progress=match mode {
                ProgressMode::Cumulative=>Progress::Cumulative(state.as_ref().map_or(0,|state|state.value)),
                _=>{
                    let mut values=Checklist::new();
                    for member in dao::members(tx,character,&achievement).await? { values.entry(member.value_type).or_default().insert(member.value); }
                    Progress::Checklist(values)
                }
            };
            let reached_milestones=dao::milestones(tx,character,0,&achievement).await?.into_iter().map(|row|ReachedMilestone { milestone:row.milestone,reached_at:row.reached_at,category_points_awarded:row.points }).collect();
            Ok(AchievementState { completed_at:state.and_then(|state|state.completed_at),progress,reached_milestones })
        }),
        |value,()| async move { Ok(value) },
    ).await
}
pub(crate) async fn get_category(db: &Db, sde: &Sde, character: i64, category: Uuid) -> Result<CategoryState, Error> {
    sde.achievements.category(&category).ok_or(Error::NotFound)?;
    db.transaction(
        move |tx, _: &mut ()| Box::pin(async move {
            infinity_storage::dao::characters::selection::lock_character(tx,character).await?;
            let score=dao::category_score(tx,character,&category).await?;
            let reached_milestones=dao::milestones(tx,character,1,&category).await?.into_iter().map(|row|CategoryReachedMilestone { milestone:row.milestone,reached_at:row.reached_at }).collect();
            Ok(CategoryState { score,reached_milestones })
        }),
        |value,()| async move { Ok(value) },
    ).await
}
pub(crate) async fn get_character_score(db: &Db, character: i64) -> Result<u32, Error> { dao::character_score(db,character).await?.ok_or(Error::NotFound) }
pub(crate) async fn get_unclaimed(db: &Db, character: i64, after: Option<&RewardSource>, limit: i64) -> Result<Vec<UnclaimedReward>, Error> {
    let after=after.map(|source| { let (kind,id,milestone)=source.parts(); (kind,*id,*milestone) });
    dao::unclaimed(db,character,after,limit).await?.into_iter().map(|row| {
        let source=match row.kind { 0=>RewardSource::Achievement { achievement:row.source,milestone:row.milestone },1=>RewardSource::Category { category:row.source,milestone:row.milestone },_=>return Err(Error::Internal(anyhow::anyhow!("invalid achievement source kind"))) };
        Ok(UnclaimedReward { source,rewards:row.rewards })
    }).collect()
}
