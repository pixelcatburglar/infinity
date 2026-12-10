//! Funded freelance creation, exact immutable quotes and canonical-draft replay.
//! Mirrors Create; ownership is the authenticated manager's current corporation.
//! Uses the existing project, reward-pool and wallet engine, not a second escrow ledger.
use infinity_core::isk::IskAmount;
use infinity_service::identity::Identity;
use infinity_storage::{dao::{projects::{self,ProjectRow,PoolRow,freelance as store},corporations::registry},jobs::Job};
use crate::{db::outbox::{self,Outbox},gateway::freelance_projects::model::{Access,Draft,Response,Refusal},lua::{self,content::{corporation_projects::model::Limit,freelance_projects}},scheduler};
use super::{refused,notices,super::{Resources,Error,model,terminal}};
fn age(value:&Option<Limit>)->Result<Option<i64>,Error>{match value{Some(Limit::Limited(n))=>Ok(Some(i64::try_from(*n).map_err(|_|Error::Invalid)?)),Some(Limit::Unlimited(_))|None=>Ok(None)}}
pub(crate) async fn create(resources:&Resources,identity:&Identity,user:i64,application:[u8;16],draft:Draft,at:i64)->Result<Response,Error>{
 let session=resources.world.online_session(identity.char_id).filter(|s|s.user_id==Some(user)&&s.corporation_id==Some(identity.corp_id)).ok_or(Error::Forbidden)?;
 let key=session.corp_account_key.filter(|key|infinity_economy::corpwallet::valid_key(*key)).ok_or(Error::WalletAccessForbidden)?;
 let canonical=serde_json::to_string(&draft).map_err(anyhow::Error::from)?;
 let since=at.checked_sub(infinity_core::time::filetime_ticks_from_seconds(resources.config.create_dedup_secs)).ok_or(Error::Invalid)?;
 // A committed replay retains its original quote even across a day or policy boundary.
 if let Some(id)=store::create_dedup(&resources.db,identity.char_id,&application,&canonical,since,at).await?{return Ok(Response::Created(model::uuid(&id)?))}
 let pin=resources.request_policy.as_ref().ok_or(Error::Unavailable)?;
 let definitions=pin.freelance_projects().ok_or(Error::Unavailable)?;
 let limits=&definitions.limits;
 if draft.configuration.as_ref().and_then(|c|c.version)!=Some(definitions.version){return Ok(refused(Refusal::OutdatedMethods))}
 let method=draft.configuration.as_ref().and_then(|c|c.method.as_ref()).and_then(|name|definitions.methods.iter().find(|m|&m.name==name)).ok_or(Error::Invalid)?;
 if !method.published{return Ok(Response::Refused{status:501,status_message:"ContributionMethodUnavailable",reason:Refusal::Unspecified})}
 let plan=match freelance_projects::prepare_create(pin,&draft,at){Ok(plan)=>plan,Err(Error::Conflict)=>return Ok(refused(Refusal::OutdatedCost)),Err(error)=>return Err(error)};
 let _content=lua::admit_content(pin)?;
 let deadline=model::filetime(draft.deadline.ok_or(Error::Invalid)?)?;
 if deadline<=at{return Err(Error::Invalid)}
 let restrictions=draft.restrictions.as_ref().ok_or(Error::Invalid)?;
 if restrictions.max_committed_participants==0||restrictions.max_committed_participants>limits.max_committed_participants_per_project{return Err(Error::Invalid)}
 let(minimum_age,maximum_age)=if let Some(ages)=&restrictions.age{(age(&ages.minimum)?,age(&ages.maximum)?)}else{(None,None)};
 if minimum_age.is_some_and(|age|age>i64::from(limits.max_character_age_days))||maximum_age.is_some_and(|age|age>i64::from(limits.max_character_age_days))||minimum_age.zip(maximum_age).is_some_and(|(min,max)|min>max){return Err(Error::Invalid)}
 let mut systems=draft.broadcast_locations.clone().ok_or(Error::Invalid)?;systems.sort_unstable();
 if systems.len()>limits.max_broadcasting_locations_per_project as usize||systems.windows(2).any(|p|p[0]==p[1]){return Err(Error::Invalid)}
 let invalid:Vec<_>=systems.iter().copied().filter(|id|resources.sde.map.system(*id).is_none()).collect();if !invalid.is_empty(){return Ok(refused(Refusal::InvalidBroadcastingLocations(invalid)))}
 let acl=match &draft.access{Some(Access::Acl(id)) if *id>0=>Some(*id),Some(Access::NoAcl(true))=>None,_=>return Err(Error::Invalid)};
 let id=model::new_id()?;
 let rate=draft.reward.ok_or(Error::Invalid)?;rate.validate().map_err(|_|Error::Invalid)?;
 let reserved=model::floor_amount(rate.nanounits(),draft.target_progress)?;
 let total=reserved.checked_add(plan.fee).ok_or(Error::Invalid)?;
 let pool=PoolRow{project_id:id.clone(),pool_index:0,asset_id:model::new_id()?,rate_nanos:rate.nanounits(),reserved,allocated:IskAmount::ZERO,paid:IskAmount::ZERO,refunded:IskAmount::ZERO,funding_key:key};
 let row=ProjectRow{id:id.clone(),corporation_id:identity.corp_id,creator_id:identity.char_id,application:application.to_vec(),draft:serde_json::to_string(&plan.engine_draft).map_err(anyhow::Error::from)?,namespace:pin.namespace().to_owned(),version:pin.version().to_owned(),created_at:at,deadline:Some(deadline),finished_at:None,status:"active".into(),target:draft.target_progress,progress:0,revision:0};
 let extension=store::Project{id:id.clone(),draft:canonical,acl,acl_deleted:false,minimum_age,maximum_age,max_committed:i64::from(restrictions.max_committed_participants),base_fee:plan.base_fee,broadcast_fee:plan.broadcasting_fee};
 let _acl=infinity_social::access_groups::lock().await;
 let _market=infinity_economy::market::lock().await;
 resources.db.transaction::<_,_,Error,Outbox,_,_,_>(|tx,outbox|{let row=row.clone();let pool=pool.clone();let extension=extension.clone();let systems=systems.clone();let max_active=limits.max_active_projects_per_corporation;let max_broadcast=limits.max_active_projects_broadcast_per_system;Box::pin(async move{
  if !registry::lock_admission(tx,&[],&[row.corporation_id],&[row.creator_id]).await?{return Err(Error::Conflict)}
  let authority=match model::manager(tx,row.creator_id,row.corporation_id).await{Ok(a)=>a,Err(Error::Forbidden)=>return Ok(refused(Refusal::CannotManageProjects)),Err(e)=>return Err(e)};
  if !infinity_economy::corpwallet::can_take(&authority,row.corporation_id,key){return Err(Error::WalletAccessForbidden)}
  if let Some(acl)=extension.acl{let membership=if infinity_storage::dao::access_groups::group(tx,acl).await?.is_some(){infinity_social::access_groups::authority::membership(tx,row.creator_id,acl).await?}else{-1};if membership!=infinity_social::access_groups::ADMIN{return Ok(refused(Refusal::CannotManageAcl))}}
  // ponytail: intentional identical copies within the replay window must change the draft.
  if let Some(id)=store::create_dedup(tx,row.creator_id,&row.application,&extension.draft,since,at).await?{return Ok(Response::Created(model::uuid(&id)?))}
  if store::active_count(tx,row.corporation_id).await?>=i64::from(max_active){return Ok(refused(Refusal::MaxActiveProjects{limit:max_active}))}
  let mut full=Vec::new();for &system in &systems{if store::broadcast_count(tx,system).await?>=i64::from(max_broadcast){full.push(system)}}
  if !full.is_empty(){return Ok(refused(Refusal::MaxBroadcastProjects{limit:max_broadcast,solar_systems:full}))}
  if !projects::instances::insert(tx,&row).await?||!store::insert(tx,&extension).await?{return Err(Error::Conflict)}
  infinity_economy::wallets::corp_debit(tx,outbox,row.corporation_id,key,total).await.map_err(|e|match e{infinity_service::call::CallError::User{ref msg,..}if msg==infinity_core::messages::MSG_NOT_ENOUGH_MONEY=>Error::InsufficientFunds,other=>Error::from(other)})?;
  projects::pools::insert(tx,&pool).await?;store::broadcast(tx,&row.id,&systems).await?;
  scheduler::schedule(tx,&Job{id:format!("{}:{}",terminal::EXPIRY_KIND,row.id),kind:terminal::EXPIRY_KIND.into(),due_at:deadline,payload:serde_json::json!({"project":row.id}).to_string()}).await?;
  notices::created(tx,outbox,&row,&extension).await?;Ok(Response::Created(model::uuid(&row.id)?))
 })},|result,outbox|std::future::ready({scheduler::wake();outbox::dispatch_world(result,outbox,&resources.world).map_err(Error::from)})).await
}
