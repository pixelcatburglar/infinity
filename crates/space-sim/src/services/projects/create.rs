//! Funded corporation project creation and caller/application/canonical-draft replay.
//! Uses current corporation authority, selected online wallet division and retained authored policy.
//! No request correlation ID substitutes for the approved domain replay key.
use infinity_core::isk::IskAmount;
use infinity_service::identity::Identity;
use infinity_storage::{dao::{corporations::registry,projects::{self,ProjectRow,PoolRow}},jobs::Job};
use crate::{db::outbox::{self,Outbox},lua::{self,content::corporation_projects::{model::{Draft,Expiry},policy}},scheduler};
use super::{Error,Resources,NAMESPACE,model,notices,queries};

/// Original goalMessenger.create_goal sends PAYMENT_PERIOD_CONTRIBUTION for ordinary pools.
const PAYMENT_PERIOD_CONTRIBUTION:i32=1;

pub(crate) async fn create(resources:&Resources,identity:&Identity,user:i64,application:[u8;16],draft:Draft,at:i64)->Result<[u8;16],Error>{
    if draft.desired_progress==0||draft.initial_progress!=0||!draft.rewards.is_empty(){return Err(Error::Invalid)}
    if draft.reward_pools.iter().any(|p|p.period!=PAYMENT_PERIOD_CONTRIBUTION||p.amount.is_none()){return Err(Error::Invalid)}
    let policy=resources.request_policy.as_ref().ok_or(Error::Unavailable)?;
    if policy.namespace()!=NAMESPACE{return Err(Error::Unavailable)}
    let plan=policy::prepare_create(policy,&draft,at)?;
    if !plan.valid{return Err(Error::Invalid)}
    if !plan.enabled{return Err(Error::Unavailable)}
    let _admission=lua::admit_content(policy)?;
    let deadline=match draft.expiry{Some(Expiry::At(stamp))=>Some(model::filetime(stamp)?),Some(Expiry::NoExpiry(_))=>None,None=>return Err(Error::Invalid)};
    if deadline.is_some_and(|deadline|deadline<=at){return Err(Error::Invalid)}
    let session=resources.world.online_session(identity.char_id).filter(|s|s.user_id==Some(user)&&s.corporation_id==Some(identity.corp_id)).ok_or(Error::Forbidden)?;
    let key=session.corp_account_key.filter(|key|infinity_economy::corpwallet::valid_key(*key)).ok_or(Error::WalletAccessForbidden)?;
    let canonical=serde_json::to_string(&draft).map_err(anyhow::Error::from)?;
    let id=model::new_id()?;
    let mut pool_rows=Vec::with_capacity(draft.reward_pools.len());let mut total=IskAmount::ZERO;
    for (index,pool) in draft.reward_pools.iter().enumerate(){
        let currency=pool.amount.ok_or(Error::Invalid)?;currency.validate().map_err(|_|Error::Invalid)?;
        let rate_nanos=currency.nanounits();let reserved=model::floor_amount(rate_nanos,draft.desired_progress)?;
        total=total.checked_add(reserved).ok_or(Error::Invalid)?;
        pool_rows.push(PoolRow{project_id:id.clone(),pool_index:i32::try_from(index).map_err(|_|Error::Invalid)?,asset_id:model::new_id()?,rate_nanos,reserved,allocated:IskAmount::ZERO,paid:IskAmount::ZERO,refunded:IskAmount::ZERO,funding_key:key});
    }
    let project=ProjectRow{id:id.clone(),corporation_id:identity.corp_id,creator_id:identity.char_id,application:application.to_vec(),draft:canonical,namespace:policy.namespace().to_owned(),version:policy.version().to_owned(),created_at:at,deadline,finished_at:None,status:"active".into(),target:draft.desired_progress,progress:0,revision:0};
    let window=infinity_core::time::filetime_ticks_from_seconds(resources.config.create_dedup_secs);
    let since=at.checked_sub(window).ok_or(Error::Invalid)?;
    let _market=infinity_economy::market::lock().await;
    resources.db.transaction::<_,_,Error,Outbox,_,_,_>(|tx,outbox|{
        let project=project.clone();let pools=pool_rows.clone();let capacity=resources.config.capacity;
        Box::pin(async move{
            if !registry::lock_admission(tx,&[],&[project.corporation_id],&[project.creator_id]).await?{return Err(Error::Conflict)}
            let authority=model::manager(tx,project.creator_id,project.corporation_id).await?;
            if !infinity_economy::corpwallet::can_take(&authority,project.corporation_id,key){return Err(Error::WalletAccessForbidden)}
            // ponytail: identical intentional copies inside this configured window must change the draft.
            if let Some(previous)=projects::receipts::create_dedup(tx,project.creator_id,&project.application,&project.draft,at,since).await?{return model::uuid(&previous)}
            if projects::instances::count_active(tx,project.corporation_id).await?>=i64::from(capacity){return Err(Error::Capacity)}
            if !projects::instances::insert(tx,&project).await?{return Err(Error::Conflict)}
            infinity_economy::wallets::corp_debit(tx,outbox,project.corporation_id,key,total).await.map_err(|error|match error{infinity_service::call::CallError::User{ref msg,..}if msg==infinity_core::messages::MSG_NOT_ENOUGH_MONEY=>Error::InsufficientFunds,other=>Error::from(other)})?;
            for pool in &pools{projects::pools::insert(tx,pool).await?;}
            if let Some(due_at)=project.deadline{scheduler::schedule(tx,&Job{id:format!("corporation-projects.expire:{}",project.id),kind:"corporation-projects.expire".into(),due_at,payload:serde_json::json!({"project":project.id}).to_string()}).await?;}
            notices::created(tx,outbox,&queries::snapshot(tx,&project).await?).await?;
            model::uuid(&project.id)
        })
    },|id,outbox|std::future::ready({scheduler::wake();outbox::dispatch_world(id,outbox,&resources.world).map_err(Error::from)})).await
}
