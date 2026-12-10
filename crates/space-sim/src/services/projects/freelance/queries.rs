//! Freelance project snapshots, discovery and privacy-scoped history pages.
//! Mirrors freelance project query APIs using the shared project/pool/rights rows.
//! ACL authority is live; retained participants keep performance and earned reads.
use infinity_service::{identity::Identity,corporation};
use infinity_storage::{Executor,dao::projects::{self,ProjectRow,freelance as store,instances::Cursor}};
use crate::gateway::freelance_projects::model::{Access,Details,Draft,Page,Participant,ProjectSnapshot,Stats};
use super::super::{Error,Resources,model};
/// freelance/project/project.proto participation and project state values.
pub(super) const COMMITTED:i32=1;
const KICKED:i32=2;
const RESIGNED:i32=3;
pub(super) fn participation_state(state:&str)->i32{match state{"committed"=>COMMITTED,"kicked"=>KICKED,"resigned"=>RESIGNED,_=>0}}
pub(super) fn draft(row:&store::Project)->Result<Draft,Error>{serde_json::from_str(&row.draft).map_err(|e|anyhow::Error::from(e).into())}
pub(super) async fn manager(ex:&(impl Executor+?Sized),character:i64,row:&ProjectRow)->Result<bool,Error>{match model::manager(ex,character,row.corporation_id).await{Ok(_)=>Ok(true),Err(Error::Forbidden)=>Ok(false),Err(error)=>Err(error)}}
pub(super) async fn acl_allows(ex:&(impl Executor+?Sized),character:i64,row:&store::Project)->Result<bool,Error>{
 if row.acl_deleted{return Ok(false)}
 let Some(acl)=row.acl else{return Ok(true)};
 if infinity_storage::dao::access_groups::group(ex,acl).await?.is_none(){return Ok(false)}
 let membership=infinity_social::access_groups::authority::membership(ex,character,acl).await?;
 Ok((infinity_social::access_groups::MEMBER..=infinity_social::access_groups::ADMIN).contains(&membership))
}
pub(super) async fn visible(ex:&(impl Executor+?Sized),character:i64,row:&ProjectRow,extension:&store::Project)->Result<bool,Error>{
 if manager(ex,character,row).await?{return Ok(true)}
 if store::participant(ex,&row.id,character).await?.is_some(){return Ok(true)}
 acl_allows(ex,character,extension).await
}
pub(crate) async fn authorized(resources:&Resources,identity:&Identity,id:&str)->Result<(ProjectRow,store::Project),Error>{
 let row=projects::instances::get(&resources.db,id).await?.filter(|r|r.status!="deleted").ok_or(Error::NotFound)?;
 let extension=store::get(&resources.db,id).await?.ok_or(Error::NotFound)?;
 if !visible(&resources.db,identity.char_id,&row,&extension).await?{return Err(Error::NotFound)}
 resources.policies.resolve(&row.namespace,&row.version)?;
 Ok((row,extension))
}
pub(super) async fn stats(ex:&(impl Executor+?Sized),row:&ProjectRow)->Result<Stats,Error>{let counts=store::counts(ex,&row.id).await?;Ok(Stats{project:model::uuid(&row.id)?,current_progress:row.progress,committed_participants:u32::try_from(counts.committed).map_err(|_|Error::Invalid)?,total_participants:u32::try_from(counts.total).map_err(|_|Error::Invalid)?,total_contributors:u32::try_from(counts.contributors).map_err(|_|Error::Invalid)?})}
pub(crate) async fn snapshot(ex:&(impl Executor+?Sized),row:&ProjectRow,extension:&store::Project)->Result<ProjectSnapshot,Error>{
 let state=match row.status.as_str(){"active"=>1,"closed"=>2,"completed"=>3,"expired"=>4,_=>return Err(Error::NotFound)};
 Ok(ProjectSnapshot{id:model::uuid(&row.id)?,draft:draft(extension)?,owner:row.corporation_id,creator:row.creator_id,state,created:model::timestamp(row.created_at),finished:row.finished_at.map(model::timestamp),stats:stats(ex,row).await?})
}
pub(crate) async fn get(resources:&Resources,identity:&Identity,id:&str,admin:bool)->Result<Details,Error>{
 let(row,extension)=authorized(resources,identity,id).await?;
 if admin&&!manager(&resources.db,identity.char_id,&row).await?{return Err(Error::Forbidden)}
 let participation=store::participant(&resources.db,id,identity.char_id).await?;
 let progress=projects::participants::get(&resources.db,id,identity.char_id).await?.map_or(0,|p|p.progress);
 let redeemed=projects::participants::entitlements(&resources.db,id,identity.char_id).await?.iter().map(|e|e.redeemed_units).min().unwrap_or(0);
 let admin=if admin{Some(if let Some(acl)=extension.acl{Access::Acl(acl)}else{Access::NoAcl(true)})}else{None};
 Ok(Details{project:snapshot(&resources.db,&row,&extension).await?,state:participation.as_ref().map_or(0,|p|participation_state(&p.state)),progress,units_unredeemed:progress.checked_sub(redeemed).ok_or(Error::Conflict)?,admin})
}
#[derive(serde::Serialize,serde::Deserialize)]
struct Token {character:i64,scope:String,last:Cursor}
fn size(page:&Page)->Result<i64,Error>{if page.size==0||page.size>super::super::model::MAX_PAGE{return Err(Error::Invalid)}Ok(i64::from(page.size))}
fn encode<T:serde::Serialize>(value:&T)->Result<String,Error>{serde_json::to_string(value).map_err(|e|anyhow::Error::from(e).into())}
pub(crate) async fn page(resources:&Resources,identity:&Identity,scope:store::Scope,tag:String,page:&Page,managed:bool)->Result<(Vec<[u8;16]>,String),Error>{
 let limit=size(page)?;
 let mut cursor=if page.token.is_empty(){None}else{let token:Token=serde_json::from_str(&page.token).map_err(|_|Error::Invalid)?;if token.character!=identity.char_id||token.scope!=tag{return Err(Error::Invalid)}model::uuid(&token.last.id)?;Some(token.last)};
 let mut result=Vec::with_capacity(limit as usize);let mut last_visible=None;
 loop{
  let ids=store::ids(&resources.db,scope,cursor.as_ref(),limit+1).await?;
  if ids.is_empty(){return Ok((result,String::new()))}
  for id in ids{
   let row=projects::instances::get(&resources.db,&id).await?.ok_or(Error::Conflict)?;
   cursor=Some(Cursor{created_at:row.created_at,id:id.clone()});
   let extension=store::get(&resources.db,&id).await?.ok_or(Error::Conflict)?;
   let allowed=if managed{manager(&resources.db,identity.char_id,&row).await?}else{visible(&resources.db,identity.char_id,&row,&extension).await?};
   if !allowed{continue}
   resources.policies.resolve(&row.namespace,&row.version)?;
   if result.len()==limit as usize{return Ok((result,encode(&Token{character:identity.char_id,scope:tag,last:last_visible.ok_or(Error::Invalid)?})?))}
   result.push(model::uuid(&id)?);last_visible=cursor.clone();
  }
 }
}
pub(crate) async fn active(resources:&Resources,identity:&Identity,corporation:Option<i64>,managed:bool)->Result<Vec<[u8;16]>,Error>{
 let owner=match corporation{Some(owner)=>owner,None=>corporation::load(&resources.db,identity.char_id).await?.filter(|a|a.live).ok_or(Error::Forbidden)?.corporation};
 let mut ids=Vec::new();let mut token=String::new();loop{let(mut chunk,next)=page(resources,identity,store::Scope::Corporation(owner),format!("active:{owner}:{managed}"),&Page{size:super::super::model::MAX_PAGE,token},managed).await?;ids.append(&mut chunk);if next.is_empty(){return Ok(ids)}token=next;}
}
#[derive(serde::Serialize,serde::Deserialize)]
struct ParticipantToken {project:String,character:i64,last:i64}
pub(crate) async fn participants(resources:&Resources,identity:&Identity,id:&str,page:&Page)->Result<(Vec<Participant>,String),Error>{
 authorized(resources,identity,id).await?;let limit=size(page)?;
 let after=if page.token.is_empty(){None}else{let t:ParticipantToken=serde_json::from_str(&page.token).map_err(|_|Error::Invalid)?;if t.project!=id||t.character!=identity.char_id{return Err(Error::Invalid)}Some(t.last)};
 let mut rows=store::participants(&resources.db,id,after,limit+1).await?;let more=rows.len()>limit as usize;if more{rows.pop();}
 let next=if more{encode(&ParticipantToken{project:id.into(),character:identity.char_id,last:rows.last().ok_or(Error::Invalid)?.character})?}else{String::new()};
 Ok((rows.into_iter().map(|p|Participant{character:p.character,state:participation_state(&p.state),progress:p.progress}).collect(),next))
}
