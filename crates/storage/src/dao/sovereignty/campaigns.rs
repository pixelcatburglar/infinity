//! Durable reinforcement campaigns; source item identities remain after Hub destruction.
//! Calendar jobs and node captures serialize on these rows; no offline capture is calculated.
use crate::Executor;
#[derive(Clone, Debug, PartialEq)]
pub struct CampaignRow {
    pub campaign_id:i64, pub source_item_id:i64, pub source_system_id:i64, pub constellation_id:i64,
    pub corporation_id:i64, pub defender_id:i64, pub ownership_epoch:i64, pub event_type:i64,
    pub source_revision:i64,
    pub starts_at:i64, pub adm:f64, pub defender_score:i64, pub state:i64, pub revision:i64,
    pub seed:i64, pub next_spawn_at:i64, pub next_ordinal:i64, pub target_nodes:i64,
    pub resolved_at:Option<i64>, pub content_namespace:String, pub content_version:String,
}
const COLS:&str="campaign_id,source_item_id,source_system_id,constellation_id,corporation_id,defender_id,ownership_epoch,source_revision,event_type,starts_at,adm,defender_score,state,revision,seed,next_spawn_at,next_ordinal,target_nodes,resolved_at,content_namespace,content_version";
impl CampaignRow {
    fn from_row(r:&tokio_postgres::Row)->Self { Self {
        source_revision:r.get("source_revision"),
        campaign_id:r.get("campaign_id"),source_item_id:r.get("source_item_id"),source_system_id:r.get("source_system_id"),constellation_id:r.get("constellation_id"),corporation_id:r.get("corporation_id"),defender_id:r.get("defender_id"),ownership_epoch:r.get("ownership_epoch"),event_type:r.get("event_type"),starts_at:r.get("starts_at"),adm:r.get("adm"),defender_score:r.get("defender_score"),state:r.get("state"),revision:r.get("revision"),seed:r.get("seed"),next_spawn_at:r.get("next_spawn_at"),next_ordinal:r.get("next_ordinal"),target_nodes:r.get("target_nodes"),resolved_at:r.get("resolved_at"),content_namespace:r.get("content_namespace"),content_version:r.get("content_version")
    } }
}
pub async fn read(ex:&(impl Executor+?Sized),id:i64)->Result<Option<CampaignRow>,crate::Error> {
    Ok(ex.query_opt(&format!("SELECT {COLS} FROM game.sov_campaigns WHERE campaign_id=$1"),&[&id]).await?.map(|r|CampaignRow::from_row(&r)))
}
pub async fn lock(ex:&(impl Executor+?Sized),id:i64)->Result<Option<CampaignRow>,crate::Error> {
    Ok(ex.query_opt(&format!("SELECT {COLS} FROM game.sov_campaigns WHERE campaign_id=$1 FOR UPDATE"),&[&id]).await?.map(|r|CampaignRow::from_row(&r)))
}
pub async fn active(ex:&(impl Executor+?Sized))->Result<Vec<CampaignRow>,crate::Error> {
    Ok(ex.query(&format!("SELECT {COLS} FROM game.sov_campaigns WHERE state IN (0,1) ORDER BY source_system_id,campaign_id"),&[]).await?.iter().map(CampaignRow::from_row).collect())
}
pub async fn for_hub(ex:&(impl Executor+?Sized),item:i64)->Result<Option<CampaignRow>,crate::Error> {
    Ok(ex.query_opt(&format!("SELECT {COLS} FROM game.sov_campaigns WHERE source_item_id=$1 AND state IN (0,1)"),&[&item]).await?.map(|r|CampaignRow::from_row(&r)))
}
pub async fn insert(ex:&(impl Executor+?Sized),r:&CampaignRow)->Result<CampaignRow,crate::Error> {
    let row=ex.query_one(&format!("INSERT INTO game.sov_campaigns (source_item_id,source_system_id,constellation_id,corporation_id,defender_id,ownership_epoch,event_type,starts_at,adm,defender_score,state,revision,seed,next_spawn_at,next_ordinal,target_nodes,content_namespace,content_version,source_revision) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,0,0,$11,$12,0,$13,$14,$15,$16) RETURNING {COLS}"),&[&r.source_item_id,&r.source_system_id,&r.constellation_id,&r.corporation_id,&r.defender_id,&r.ownership_epoch,&r.event_type,&r.starts_at,&r.adm,&r.defender_score,&r.seed,&r.next_spawn_at,&r.target_nodes,&r.content_namespace,&r.content_version,&r.source_revision]).await?;
    Ok(CampaignRow::from_row(&row))
}
pub async fn update(ex:&(impl Executor+?Sized),expected:&CampaignRow,r:&CampaignRow)->Result<bool,crate::Error> {
    Ok(ex.execute("UPDATE game.sov_campaigns SET defender_score=$3,state=$4,revision=revision+1,next_spawn_at=$5,next_ordinal=$6,target_nodes=$7,resolved_at=$8 WHERE campaign_id=$1 AND revision=$2 AND state IN (0,1)",&[&r.campaign_id,&expected.revision,&r.defender_score,&r.state,&r.next_spawn_at,&r.next_ordinal,&r.target_nodes,&r.resolved_at]).await?==1)
}
pub async fn for_source(ex:&(impl Executor+?Sized),system:i64)->Result<Vec<CampaignRow>,crate::Error> {
    Ok(ex.query(&format!("SELECT {COLS} FROM game.sov_campaigns WHERE source_system_id=$1 AND state IN (0,1) ORDER BY campaign_id"),&[&system]).await?.iter().map(CampaignRow::from_row).collect())
}
/// Non-ownership Hub revisions preserve the battle while fencing old source observations.
pub async fn rebind(ex:&(impl Executor+?Sized),hub:i64,revision:i64,corporation:i64)->Result<Vec<CampaignRow>,crate::Error> {
    Ok(ex.query(&format!("UPDATE game.sov_campaigns SET source_revision=$2,corporation_id=$3,revision=revision+1 WHERE source_item_id=$1 AND state IN (0,1) RETURNING {COLS}"),&[&hub,&revision,&corporation]).await?.iter().map(CampaignRow::from_row).collect())
}
