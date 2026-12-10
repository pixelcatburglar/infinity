//! Domain-specific creation replay and immutable contribution receipts.
//! Uses project rows and game.corporation_project_receipts; no transport replay framework.
use crate::Executor;

/// Full normalized draft equality includes the absolute deadline and every oneof presence.
pub async fn create_dedup(ex:&(impl Executor+?Sized),caller:i64,application:&[u8],draft:&str,at:i64,since:i64)->Result<Option<String>,crate::Error>{
    Ok(ex.query_opt("SELECT p.project_id::text AS project_id FROM game.corporation_projects p WHERE creator_id=$1 AND application=$2 AND draft=$3::text::jsonb AND created_at BETWEEN $4 AND $5 AND NOT EXISTS(SELECT 1 FROM game.freelance_projects f WHERE f.project_id=p.project_id) ORDER BY created_at DESC,project_id DESC LIMIT 1",&[&caller,&application,&draft,&since,&at]).await?.map(|r|r.get("project_id")))
}
pub async fn insert_fact(ex:&(impl Executor+?Sized),id:&str,source:&str,actor:i64,units:u64,at:i64)->Result<bool,crate::Error>{
    Ok(ex.execute("INSERT INTO game.corporation_project_receipts(project_id,source_key,character_id,units,accepted_at) VALUES($1::text::uuid,$2,$3,$4::text::numeric,$5) ON CONFLICT(project_id,source_key) DO NOTHING",&[&id,&source,&actor,&units.to_string(),&at]).await?==1)
}
pub async fn has_fact(ex:&(impl Executor+?Sized),id:&str,source:&str)->Result<bool,crate::Error>{
    Ok(ex.query_opt("SELECT source_key FROM game.corporation_project_receipts WHERE project_id=$1::text::uuid AND source_key=$2",&[&id,&source]).await?.is_some())
}
