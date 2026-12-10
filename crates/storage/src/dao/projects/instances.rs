//! Corporation project snapshots, complete candidate sets and guarded lifecycle transitions.
//! Reads and writes game.corporation_projects; authorization and policy remain outside storage.
use crate::Executor;
use super::{ProjectRow, count};

const COLUMNS: &str = "project_id::text AS project_id,corporation_id,creator_id,application,draft::text AS draft,namespace,version,created_at,deadline,finished_at,status,target::text AS target,progress::text AS progress,revision";
impl ProjectRow {
    fn from_row(row: &tokio_postgres::Row) -> Result<Self, crate::Error> {
        Ok(Self { id: row.try_get("project_id")?, corporation_id: row.try_get("corporation_id")?, creator_id: row.try_get("creator_id")?, application: row.try_get("application")?, draft: row.try_get("draft")?, namespace: row.try_get("namespace")?, version: row.try_get("version")?, created_at: row.try_get("created_at")?, deadline: row.try_get("deadline")?, finished_at: row.try_get("finished_at")?, status: row.try_get("status")?, target: count(row,"target")?, progress: count(row,"progress")?, revision: row.try_get("revision")? })
    }
}
pub async fn get(ex: &(impl Executor + ?Sized), id: &str) -> Result<Option<ProjectRow>, crate::Error> {
    ex.query_opt(&format!("SELECT {COLUMNS} FROM game.corporation_projects WHERE project_id=$1::text::uuid"), &[&id]).await?.as_ref().map(ProjectRow::from_row).transpose()
}
/// Locks the complete supplied UUID union in canonical order; callers compare revisions and membership.
pub async fn lock_sorted(ex: &(impl Executor + ?Sized), ids: &[String]) -> Result<Vec<ProjectRow>, crate::Error> {
    if ids.windows(2).any(|pair| pair[0] >= pair[1]) { return Err(super::invalid(anyhow::anyhow!("project IDs must be sorted and unique"))); }
    ex.query(&format!("SELECT {COLUMNS} FROM game.corporation_projects WHERE project_id=ANY(SELECT unnest($1::text[])::uuid) ORDER BY project_id FOR UPDATE"), &[&ids]).await?.iter().map(ProjectRow::from_row).collect()
}
pub async fn insert(ex: &(impl Executor + ?Sized), row: &ProjectRow) -> Result<bool, crate::Error> {
    Ok(ex.execute("INSERT INTO game.corporation_projects(project_id,corporation_id,creator_id,application,draft,namespace,version,created_at,deadline,finished_at,status,target,progress,revision) VALUES($1::text::uuid,$2,$3,$4,$5::text::jsonb,$6,$7,$8,$9,$10,$11,$12::text::numeric,$13::text::numeric,$14) ON CONFLICT DO NOTHING", &[&row.id,&row.corporation_id,&row.creator_id,&row.application,&row.draft,&row.namespace,&row.version,&row.created_at,&row.deadline,&row.finished_at,&row.status,&row.target.to_string(),&row.progress.to_string(),&row.revision]).await? == 1)
}
pub async fn count_active(ex: &(impl Executor + ?Sized), corporation: i64) -> Result<i64, crate::Error> {
    Ok(ex.query_one("SELECT count(*) AS count FROM game.corporation_projects p WHERE corporation_id=$1 AND status='active' AND NOT EXISTS(SELECT 1 FROM game.freelance_projects f WHERE f.project_id=p.project_id)", &[&corporation]).await?.try_get("count")?)
}
/// No arbitrary limit: preparation and terminal revalidation must see rejected candidates too.
pub async fn candidates(ex: &(impl Executor + ?Sized), corporation: i64) -> Result<Vec<ProjectRow>, crate::Error> {
    ex.query(&format!("SELECT {COLUMNS} FROM game.corporation_projects WHERE corporation_id=$1 AND status='active' ORDER BY project_id"), &[&corporation]).await?.iter().map(ProjectRow::from_row).collect()
}
pub async fn update_progress(ex: &(impl Executor + ?Sized), old: &ProjectRow, progress: u64) -> Result<bool, crate::Error> {
    Ok(ex.execute("UPDATE game.corporation_projects SET progress=$3::text::numeric,revision=revision+1 WHERE project_id=$1::text::uuid AND revision=$2 AND status='active' AND $3::text::numeric BETWEEN progress AND target", &[&old.id,&old.revision,&progress.to_string()]).await? == 1)
}
pub async fn finish(ex: &(impl Executor + ?Sized), id: &str, revision: i64, status: &str, at: i64) -> Result<bool, crate::Error> {
    Ok(ex.execute("UPDATE game.corporation_projects SET status=$3,finished_at=$4,revision=revision+1 WHERE project_id=$1::text::uuid AND revision=$2 AND status='active' AND $3 IN ('closed','completed','expired') AND ($3<>'completed' OR progress=target)", &[&id,&revision,&status,&at]).await? == 1)
}
pub async fn delete_zero(ex: &(impl Executor + ?Sized), id: &str, revision: i64, at: i64) -> Result<bool, crate::Error> {
    Ok(ex.execute("UPDATE game.corporation_projects p SET status='deleted',finished_at=$3,revision=revision+1 WHERE project_id=$1::text::uuid AND revision=$2 AND progress=0 AND status<>'deleted' AND NOT EXISTS(SELECT 1 FROM game.corporation_project_entitlements e WHERE e.project_id=p.project_id AND e.earned>e.paid) AND NOT EXISTS(SELECT 1 FROM game.corporation_project_pools w WHERE w.project_id=p.project_id AND w.reserved<>w.paid+w.refunded) AND NOT EXISTS(SELECT 1 FROM game.freelance_project_deliveries d WHERE d.project_id=p.project_id AND d.status='escrowed')", &[&id,&revision,&at]).await? == 1)
}
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Cursor { pub created_at: i64, pub id: String }
#[derive(Clone, Copy)]
pub enum Scope { Active, Inactive { start: i64, end: i64 }, Mine { character: i64 } }
pub async fn page(ex: &(impl Executor + ?Sized), corporation: i64, scope: Scope, cursor: Option<&Cursor>, limit: i64) -> Result<Vec<ProjectRow>, crate::Error> {
    let (kind,start,end,character) = match scope { Scope::Active => ("active",None,None,None), Scope::Inactive { start,end } => ("inactive",Some(start),Some(end),None), Scope::Mine { character } => ("mine",None,None,Some(character)) };
    let before = cursor.map(|c|c.created_at); let id = cursor.map(|c|c.id.as_str());
    ex.query(&format!("SELECT {COLUMNS} FROM game.corporation_projects p WHERE status<>'deleted' AND NOT EXISTS(SELECT 1 FROM game.freelance_projects f WHERE f.project_id=p.project_id) AND (($2='active' AND corporation_id=$1 AND status='active') OR ($2='inactive' AND corporation_id=$1 AND status<>'active' AND finished_at >= $3 AND finished_at < $4) OR ($2='mine' AND EXISTS(SELECT 1 FROM game.corporation_project_entitlements e JOIN game.corporation_project_participants a USING(project_id,character_id) WHERE e.project_id=p.project_id AND e.character_id=$5 AND (e.earned>e.paid OR e.redeemed_units<a.progress)))) AND ($6::bigint IS NULL OR (created_at,project_id)<($6,$7::text::uuid)) ORDER BY created_at DESC,project_id DESC LIMIT $8"), &[&corporation,&kind,&start,&end,&character,&before,&id,&limit]).await?.iter().map(ProjectRow::from_row).collect()
}
