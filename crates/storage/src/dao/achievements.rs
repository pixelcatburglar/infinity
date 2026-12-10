//! Achievement dynamic rows and immutable earned reward snapshots.
//! Uses game.achievement_* only; catalogue rules and wire projections belong
//! to callers. The shared progress driver owns receipts and transactions.
use crate::{Error, Executor};
use serde::{Deserialize, Serialize};
use tokio_postgres::Row;
pub type Id = [u8; infinity_core::consts::UUID_LEN];

fn invalid(error: impl Into<anyhow::Error>) -> Error { Error::Progress(error.into()) }
fn id(row: &Row, column: &str) -> Result<Id, Error> {
    row.get::<_, Vec<u8>>(column).try_into().map_err(|_| invalid(anyhow::anyhow!("invalid achievement UUID")))
}
fn unsigned(row: &Row, column: &str) -> Result<u64, Error> { row.get::<_, String>(column).parse().map_err(invalid) }
fn score(row: &Row, column: &str) -> Result<u32, Error> { u32::try_from(row.get::<_, i64>(column)).map_err(invalid) }
pub struct Character { pub total_score: u32, pub cutoff: i64 }
pub struct State {
    pub value: u64, pub completed_at: Option<i64>, pub cutoff: i64, pub qa_sequence: u64,
    pub binary_remainder: infinity_core::binary_amount::BinaryAmount, pub isk_remainder: u8,
}
impl State {
    fn from_row(row: &Row) -> Result<Self, Error> {
        Ok(Self { value: unsigned(row,"value")?, completed_at: row.get("completed_at"), cutoff: row.get("cutoff"), qa_sequence: unsigned(row,"qa_sequence")?,
            binary_remainder: serde_json::from_str(&row.get::<_,String>("binary_remainder")).map_err(invalid)?,
            isk_remainder: u8::try_from(row.get::<_,i16>("isk_remainder")).map_err(invalid)? })
    }
}
pub struct Member { pub value_type: String, pub value: String }
pub struct Milestone { pub source: Id, pub milestone: Id, pub reached_at: i64, pub points: u32 }
impl Milestone {
    fn from_row(row: &Row) -> Result<Self, Error> { Ok(Self { source: id(row,"source_id")?, milestone: id(row,"milestone_id")?, reached_at: row.get("reached_at"), points: score(row,"points")? }) }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum RewardPayload { Isk(u64), Sp(u64), Item { type_id: u32, quantity: u64 }, Title(Id) }
pub struct Reward { pub id: Id, pub payload: RewardPayload, pub claimed: bool }
pub struct Unclaimed { pub kind: i16, pub source: Id, pub milestone: Id, pub rewards: Vec<Id> }

/// The character row precedes the domain row, matching title ownership grants.
pub async fn lock(ex: &(impl Executor + ?Sized), character: i64) -> Result<Character, Error> {
    crate::dao::characters::selection::lock_character(ex, character).await?;
    ex.execute("INSERT INTO game.achievement_characters(character_id) VALUES ($1) ON CONFLICT DO NOTHING", &[&character]).await?;
    let row = ex.query_one("SELECT total_score, cutoff FROM game.achievement_characters WHERE character_id=$1 FOR UPDATE", &[&character]).await?;
    Ok(Character { total_score: score(&row,"total_score")?, cutoff: row.get("cutoff") })
}
pub async fn character_score(ex: &(impl Executor + ?Sized), character: i64) -> Result<Option<u32>, Error> {
    ex.query_opt("SELECT COALESCE(a.total_score,0)::bigint AS total_score FROM game.characters c LEFT JOIN game.achievement_characters a ON a.character_id=c.character_id WHERE c.character_id=$1 AND NOT c.deleted", &[&character]).await?.map(|row| score(&row,"total_score")).transpose()
}
pub async fn state(ex: &(impl Executor + ?Sized), character: i64, achievement: &Id) -> Result<Option<State>, Error> {
    ex.query_opt("SELECT value::text AS value,completed_at,cutoff,qa_sequence::text AS qa_sequence,binary_remainder::text AS binary_remainder,isk_remainder FROM game.achievement_states WHERE character_id=$1 AND achievement_id=$2", &[&character,&achievement.as_slice()]).await?.as_ref().map(State::from_row).transpose()
}
pub async fn ensure_state(ex: &(impl Executor + ?Sized), character: i64, achievement: &Id) -> Result<(), Error> {
    ex.execute("INSERT INTO game.achievement_states(character_id,achievement_id) VALUES ($1,$2) ON CONFLICT DO NOTHING", &[&character,&achievement.as_slice()]).await?;
    Ok(())
}
pub async fn save_state(ex: &(impl Executor + ?Sized), character: i64, achievement: &Id, value: u64, completed_at: Option<i64>, qa_sequence: u64) -> Result<(), Error> {
    let value=value.to_string(); let qa_sequence=qa_sequence.to_string();
    ex.execute("UPDATE game.achievement_states SET value=$3::text::numeric,completed_at=$4,qa_sequence=$5::text::numeric WHERE character_id=$1 AND achievement_id=$2", &[&character,&achievement.as_slice(),&value,&completed_at,&qa_sequence]).await?;
    Ok(())
}
pub async fn save_remainders(ex: &(impl Executor + ?Sized), character: i64, achievement: &Id, binary: &infinity_core::binary_amount::BinaryAmount, cents: u8) -> Result<(), Error> {
    let binary=serde_json::to_string(binary).map_err(invalid)?;
    ex.execute("UPDATE game.achievement_states SET binary_remainder=$3::text::jsonb,isk_remainder=$4 WHERE character_id=$1 AND achievement_id=$2", &[&character,&achievement.as_slice(),&binary,&i16::from(cents)]).await?;
    Ok(())
}
pub async fn members(ex: &(impl Executor + ?Sized), character: i64, achievement: &Id) -> Result<Vec<Member>, Error> {
    Ok(ex.query("SELECT value_type,value FROM game.achievement_members WHERE character_id=$1 AND achievement_id=$2 ORDER BY value_type,value", &[&character,&achievement.as_slice()]).await?.iter().map(|row| Member { value_type: row.get("value_type"),value: row.get("value") }).collect())
}
pub async fn add_member(ex: &(impl Executor + ?Sized), character: i64, achievement: &Id, member: &Member, artificial: bool) -> Result<bool, Error> {
    Ok(ex.execute("INSERT INTO game.achievement_members(character_id,achievement_id,value_type,value,artificial) VALUES ($1,$2,$3,$4,$5) ON CONFLICT DO NOTHING", &[&character,&achievement.as_slice(),&member.value_type,&member.value,&artificial]).await? != 0)
}
pub async fn milestones(ex: &(impl Executor + ?Sized), character: i64, kind: i16, source: &Id) -> Result<Vec<Milestone>, Error> {
    ex.query("SELECT source_id,milestone_id,reached_at,points FROM game.achievement_milestones WHERE character_id=$1 AND source_kind=$2 AND source_id=$3 ORDER BY reached_at,milestone_id", &[&character,&kind,&source.as_slice()]).await?.iter().map(Milestone::from_row).collect()
}
pub async fn achievement_milestones(ex: &(impl Executor + ?Sized), character: i64) -> Result<Vec<Milestone>, Error> {
    ex.query("SELECT source_id,milestone_id,reached_at,points FROM game.achievement_milestones WHERE character_id=$1 AND source_kind=0 ORDER BY source_id,milestone_id", &[&character]).await?.iter().map(Milestone::from_row).collect()
}
pub async fn reach(ex: &(impl Executor + ?Sized), character: i64, kind: i16, source: &Id, milestone: &Id, at: i64, points: u32) -> Result<bool, Error> {
    Ok(ex.execute("INSERT INTO game.achievement_milestones(character_id,source_kind,source_id,milestone_id,reached_at,points) VALUES($1,$2,$3,$4,$5,$6) ON CONFLICT DO NOTHING", &[&character,&kind,&source.as_slice(),&milestone.as_slice(),&at,&i64::from(points)]).await? != 0)
}
pub async fn category_score(ex: &(impl Executor + ?Sized), character: i64, category: &Id) -> Result<u32, Error> {
    ex.query_opt("SELECT score FROM game.achievement_category_states WHERE character_id=$1 AND category_id=$2", &[&character,&category.as_slice()]).await?.map(|row| score(&row,"score")).transpose().map(|value| value.unwrap_or(0))
}
pub async fn save_category_score(ex: &(impl Executor + ?Sized), character: i64, category: &Id, value: u32) -> Result<(), Error> {
    ex.execute("INSERT INTO game.achievement_category_states(character_id,category_id,score) VALUES ($1,$2,$3) ON CONFLICT(character_id,category_id) DO UPDATE SET score=EXCLUDED.score", &[&character,&category.as_slice(),&i64::from(value)]).await?;
    Ok(())
}
pub async fn save_total_score(ex: &(impl Executor + ?Sized), character: i64, value: u32) -> Result<(), Error> {
    ex.execute("UPDATE game.achievement_characters SET total_score=$2 WHERE character_id=$1", &[&character,&i64::from(value)]).await?;
    Ok(())
}
pub async fn earn(ex: &(impl Executor + ?Sized), character: i64, kind: i16, source: &Id, milestone: &Id, reward: &Id, payload: &RewardPayload, at: i64, version: &str) -> Result<(), Error> {
    let payload=serde_json::to_string(payload).map_err(invalid)?;
    ex.execute("INSERT INTO game.achievement_reward_entitlements(character_id,source_kind,source_id,milestone_id,reward_id,payload,earned_at,definition_version) VALUES($1,$2,$3,$4,$5,$6::text::jsonb,$7,$8) ON CONFLICT DO NOTHING", &[&character,&kind,&source.as_slice(),&milestone.as_slice(),&reward.as_slice(),&payload,&at,&version]).await?;
    Ok(())
}
pub async fn rewards(ex: &(impl Executor + ?Sized), character: i64, kind: i16, source: &Id, milestone: &Id) -> Result<Vec<Reward>, Error> {
    ex.query("SELECT e.reward_id,e.payload::text AS payload,c.reward_id IS NOT NULL AS claimed FROM game.achievement_reward_entitlements e LEFT JOIN game.achievement_reward_claims c USING(character_id,source_kind,source_id,milestone_id,reward_id) WHERE e.character_id=$1 AND e.source_kind=$2 AND e.source_id=$3 AND e.milestone_id=$4 ORDER BY e.reward_id", &[&character,&kind,&source.as_slice(),&milestone.as_slice()]).await?.iter().map(|row| Ok(Reward { id: id(row,"reward_id")?,payload: serde_json::from_str(&row.get::<_,String>("payload")).map_err(invalid)?,claimed: row.get("claimed") })).collect()
}
pub async fn claim(ex: &(impl Executor + ?Sized), character: i64, kind: i16, source: &Id, milestone: &Id, reward: &Id, at: i64, delivery: &str) -> Result<bool, Error> {
    Ok(ex.execute("INSERT INTO game.achievement_reward_claims(character_id,source_kind,source_id,milestone_id,reward_id,claimed_at,delivery) VALUES($1,$2,$3,$4,$5,$6,$7::text::jsonb) ON CONFLICT DO NOTHING", &[&character,&kind,&source.as_slice(),&milestone.as_slice(),&reward.as_slice(),&at,&delivery]).await? != 0)
}
pub async fn unclaimed(ex: &(impl Executor + ?Sized), character: i64, after: Option<(i16,Id,Id)>, limit: i64) -> Result<Vec<Unclaimed>, Error> {
    let (kind,source,milestone)=after.unwrap_or((-1,[0;infinity_core::consts::UUID_LEN],[0;infinity_core::consts::UUID_LEN]));
    let rows=ex.query("SELECT e.source_kind,e.source_id,e.milestone_id,array_agg(e.reward_id ORDER BY e.reward_id) AS rewards FROM game.achievement_reward_entitlements e WHERE e.character_id=$1 AND (e.source_kind,e.source_id,e.milestone_id)>($2,$3,$4) AND NOT EXISTS(SELECT 1 FROM game.achievement_reward_claims c WHERE (c.character_id,c.source_kind,c.source_id,c.milestone_id,c.reward_id)=(e.character_id,e.source_kind,e.source_id,e.milestone_id,e.reward_id)) GROUP BY e.source_kind,e.source_id,e.milestone_id ORDER BY e.source_kind,e.source_id,e.milestone_id LIMIT $5", &[&character,&kind,&source.as_slice(),&milestone.as_slice(),&limit]).await?;
    rows.iter().map(|row| Ok(Unclaimed { kind:row.get("source_kind"),source:id(row,"source_id")?,milestone:id(row,"milestone_id")?,rewards:row.get::<_,Vec<Vec<u8>>>("rewards").into_iter().map(|value|value.try_into().map_err(|_|invalid(anyhow::anyhow!("invalid achievement reward UUID")))).collect::<Result<_,_>>()? })).collect()
}
/// Reset only mutable state and unclaimed entitlements. Claimed snapshots and
/// the platform's delivery receipts are deliberately never deleted.
pub async fn reset(ex: &(impl Executor + ?Sized), character: i64, achievement: Option<&Id>, categories: &[Id], at: i64) -> Result<(), Error> {
    let achievement=achievement.map(|id|id.to_vec());
    ex.execute("DELETE FROM game.achievement_members WHERE character_id=$1 AND ($2::bytea IS NULL OR achievement_id=$2)", &[&character,&achievement]).await?;
    ex.execute("UPDATE game.achievement_states SET value=0,completed_at=NULL,cutoff=GREATEST(cutoff,$3),binary_remainder='{\"coefficient\":\"0\",\"exponent\":0}'::jsonb,isk_remainder=0 WHERE character_id=$1 AND ($2::bytea IS NULL OR achievement_id=$2)", &[&character,&achievement,&at]).await?;
    if achievement.is_none() { ex.execute("UPDATE game.achievement_characters SET cutoff=GREATEST(cutoff,$2) WHERE character_id=$1", &[&character,&at]).await?; }
    let categories:Vec<Vec<u8>>=categories.iter().map(|id|id.to_vec()).collect();
    ex.execute("DELETE FROM game.achievement_milestones WHERE character_id=$1 AND (($2::bytea IS NULL) OR (source_kind=0 AND source_id=$2) OR (source_kind=1 AND source_id=ANY($3::bytea[])))", &[&character,&achievement,&categories]).await?;
    ex.execute("DELETE FROM game.achievement_reward_entitlements e WHERE character_id=$1 AND (($2::bytea IS NULL) OR (source_kind=0 AND source_id=$2) OR (source_kind=1 AND source_id=ANY($3::bytea[]))) AND NOT EXISTS(SELECT 1 FROM game.achievement_reward_claims c WHERE (c.character_id,c.source_kind,c.source_id,c.milestone_id,c.reward_id)=(e.character_id,e.source_kind,e.source_id,e.milestone_id,e.reward_id))", &[&character,&achievement,&categories]).await?;
    Ok(())
}
