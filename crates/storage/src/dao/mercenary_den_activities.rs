//! Durable frozen mercenary activity offers and generation clocks.
//! Mirrors mercenaryden activity attributes; callers own transactions and policy.
//! These rows retain old content identities, not static dungeon definitions.
use crate::{Error,Executor};
macro_rules! columns {()=>{"id,den_id,owner_id,system_id,template_id,name_id,description_id,content_version,reward_version,development_impact,anarchy_impact,infomorph_bonus,generated_at,expires_at,started_at,completed_at,status,development_delta,anarchy_delta,infomorph_delta,generation_ordinal"};}
#[derive(Clone,Debug)]
pub struct Row {
    pub id:String,pub den_id:i64,pub owner_id:i64,pub system_id:i64,pub template_id:i64,
    pub name_id:i64,pub description_id:i64,pub content_version:String,pub reward_version:String,
    pub development_impact:i64,pub anarchy_impact:i64,pub infomorph_bonus:i64,
    pub generated_at:i64,pub expires_at:i64,pub started_at:Option<i64>,pub completed_at:Option<i64>,
    pub status:String,pub development_delta:i64,pub anarchy_delta:i64,pub infomorph_delta:i64,
    pub generation_ordinal:i64,
}
impl Row {fn from_row(r:&tokio_postgres::Row)->Self {Self {
    id:r.get("id"),den_id:r.get("den_id"),owner_id:r.get("owner_id"),system_id:r.get("system_id"),template_id:r.get("template_id"),name_id:r.get("name_id"),description_id:r.get("description_id"),content_version:r.get("content_version"),reward_version:r.get("reward_version"),development_impact:r.get("development_impact"),anarchy_impact:r.get("anarchy_impact"),infomorph_bonus:r.get("infomorph_bonus"),generated_at:r.get("generated_at"),expires_at:r.get("expires_at"),started_at:r.get("started_at"),completed_at:r.get("completed_at"),status:r.get("status"),development_delta:r.get("development_delta"),anarchy_delta:r.get("anarchy_delta"),infomorph_delta:r.get("infomorph_delta"),
    generation_ordinal:r.get("generation_ordinal"),
}}}
pub async fn get(ex:&(impl Executor+?Sized),id:&str)->Result<Option<Row>,Error> {Ok(ex.query_opt(concat!("SELECT ",columns!()," FROM game.mercenary_den_activities WHERE id=$1"),&[&id]).await?.as_ref().map(Row::from_row))}
pub async fn lock(ex:&(impl Executor+?Sized),id:&str)->Result<Option<Row>,Error> {Ok(ex.query_opt(concat!("SELECT ",columns!()," FROM game.mercenary_den_activities WHERE id=$1 FOR UPDATE"),&[&id]).await?.as_ref().map(Row::from_row))}
pub async fn list(ex:&(impl Executor+?Sized),den:i64)->Result<Vec<Row>,Error> {Ok(ex.query(concat!("SELECT ",columns!()," FROM game.mercenary_den_activities WHERE den_id=$1 AND status IN ('offered','started') ORDER BY id"),&[&den]).await?.iter().map(Row::from_row).collect())}
pub async fn insert(ex:&(impl Executor+?Sized),r:&Row)->Result<bool,Error> {Ok(ex.execute("INSERT INTO game.mercenary_den_activities (id,den_id,owner_id,system_id,template_id,name_id,description_id,content_version,reward_version,development_impact,anarchy_impact,infomorph_bonus,generated_at,expires_at,status,generation_ordinal) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,'offered',$15) ON CONFLICT DO NOTHING",&[&r.id,&r.den_id,&r.owner_id,&r.system_id,&r.template_id,&r.name_id,&r.description_id,&r.content_version,&r.reward_version,&r.development_impact,&r.anarchy_impact,&r.infomorph_bonus,&r.generated_at,&r.expires_at,&r.generation_ordinal]).await?==1)}
pub async fn start(ex:&(impl Executor+?Sized),id:&str,at:i64)->Result<bool,Error> {Ok(ex.execute("UPDATE game.mercenary_den_activities SET status='started',started_at=$2 WHERE id=$1 AND status='offered' AND expires_at>$2",&[&id,&at]).await?==1)}
pub async fn terminal(ex:&(impl Executor+?Sized),id:&str,status:&str,at:i64,deltas:[i64;3])->Result<bool,Error> {Ok(ex.execute("UPDATE game.mercenary_den_activities SET status=$2,completed_at=$3,development_delta=$4,anarchy_delta=$5,infomorph_delta=$6 WHERE id=$1 AND status IN ('offered','started')",&[&id,&status,&at,&deltas[0],&deltas[1],&deltas[2]]).await?==1)}
pub async fn started_unexpired(ex:&(impl Executor+?Sized),den:i64,at:i64)->Result<Vec<Row>,Error> {Ok(ex.query(concat!("SELECT ",columns!()," FROM game.mercenary_den_activities WHERE den_id=$1 AND started_at IS NOT NULL AND expires_at>$2 ORDER BY id"),&[&den,&at]).await?.iter().map(Row::from_row).collect())}
#[derive(Clone,Debug)]
pub struct Clock {pub den_id:i64,pub next_at:i64,pub ordinal:i64}
pub async fn clock(ex:&(impl Executor+?Sized),den:i64,first:i64)->Result<Clock,Error> {
    ex.execute("INSERT INTO game.mercenary_den_activity_clocks (den_id,next_at,ordinal) VALUES ($1,$2,0) ON CONFLICT DO NOTHING",&[&den,&first]).await?;
    let r=ex.query_one("SELECT den_id,next_at,ordinal FROM game.mercenary_den_activity_clocks WHERE den_id=$1 FOR UPDATE",&[&den]).await?;
    Ok(Clock{den_id:r.get("den_id"),next_at:r.get("next_at"),ordinal:r.get("ordinal")})
}
pub async fn save_clock(ex:&(impl Executor+?Sized),c:&Clock)->Result<(),Error> {ex.execute("UPDATE game.mercenary_den_activity_clocks SET next_at=$2,ordinal=$3 WHERE den_id=$1",&[&c.den_id,&c.next_at,&c.ordinal]).await?;Ok(())}
