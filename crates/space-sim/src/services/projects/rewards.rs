//! Exact project claims, pool allocation and terminal unallocated-principal refunds.
//! Uses project earned-right rows and the shared economy wallet operations; no Lua runs here.
use infinity_core::{binary_amount::rational::RationalAmount,isk::IskAmount};
use infinity_storage::{Executor,dao::projects::{self,ProjectRow}};
use infinity_service::identity::Identity;
use crate::db::outbox::{self,Outbox};
use super::{Error,Resources,model,notices};

/// Called only after the full candidate and actor-participant dependencies are admitted.
/// `participant_remainder` is the next carry of this actor alone, never a project-wide sum.
pub(crate) async fn accept_in<E:Send>(tx:&(impl Executor+?Sized),outbox:&mut Outbox<E>,project:&ProjectRow,actor:i64,absolute_progress:u64,participant_remainder:&RationalAmount,source:&str,at:i64)->Result<(),Error>{
    let participant=projects::participants::get(tx,&project.id,actor).await?;
    let previous=participant.as_ref().map_or(0,|p|p.progress);
    if projects::receipts::has_fact(tx,&project.id,source).await?{
        return Ok(());
    }
    let delta=absolute_progress.checked_sub(project.progress).filter(|_|absolute_progress<=project.target).ok_or(Error::Conflict)?;
    if project.status!="active"||project.deadline.is_some_and(|deadline|at>=deadline){return Err(Error::Conflict)}
    if delta==0&&participant.as_ref().map_or_else(||*participant_remainder==RationalAmount::default(),|p|p.remainder==*participant_remainder){return Ok(())}
    if delta>0&&!projects::instances::update_progress(tx,project,absolute_progress).await?{return Err(Error::Conflict)}
    if !projects::receipts::insert_fact(tx,&project.id,source,actor,delta,at).await?{return Err(Error::Conflict)}
    let current_personal=previous.checked_add(delta).ok_or(Error::Conflict)?;
    let personal=projects::participants::apply_progress(tx,&project.id,actor,participant.as_ref().map(|p|p.revision),current_personal,participant_remainder).await?.ok_or(Error::Conflict)?;
    if delta>0{
        let prior=projects::participants::entitlements(tx,&project.id,actor).await?;
        for pool in projects::pools::for_project(tx,&project.id).await?{
            let earned=model::floor_amount(pool.rate_nanos,personal.progress)?;
            let old=prior.iter().find(|e|e.pool_index==pool.pool_index).map_or(IskAmount::ZERO,|e|e.earned);
            let increment=earned.checked_sub(old).ok_or(Error::Conflict)?;
            if !projects::pools::allocate(tx,&project.id,pool.pool_index,increment).await?||!projects::participants::upsert_entitlement(tx,&project.id,pool.pool_index,actor,earned).await?{return Err(Error::Conflict)}
        }
        notices::contributed(outbox,project,actor,previous,personal.progress,at)?;
        notices::progressed(tx,outbox,project,absolute_progress).await?;
    }
    let completed=project.progress<project.target&&absolute_progress==project.target;
    if completed{super::terminal::on_completed_in(tx,outbox,project,at).await?;}
    Ok(())
}

/// Caller holds the project row lock; current membership is deliberately not needed for earned rights.
pub(crate) async fn redeem_in(tx:&(impl Executor+?Sized),outbox:&mut Outbox,project:&ProjectRow,character:i64)->Result<(),Error>{
    let participant=projects::participants::get(tx,&project.id,character).await?.ok_or(Error::NotFound)?;
    let mut total=IskAmount::ZERO;let mut redeemed_units=0;
    for entitlement in projects::participants::entitlements(tx,&project.id,character).await?{
        let amount=entitlement.earned.checked_sub(entitlement.paid).ok_or(Error::Conflict)?;
        if amount.is_zero()&&entitlement.redeemed_units==participant.progress{continue}
        if !projects::pools::record_payment(tx,&project.id,entitlement.pool_index,amount).await?||!projects::participants::record_payment(tx,&entitlement,amount,participant.progress).await?{return Err(Error::Conflict)}
        total=total.checked_add(amount).ok_or(Error::Invalid)?;
        redeemed_units=redeemed_units.max(participant.progress.checked_sub(entitlement.redeemed_units).ok_or(Error::Conflict)?);
    }
    if !total.is_zero(){infinity_economy::wallets::credit(tx,outbox,character,total).await?;}
    if redeemed_units>0{notices::redeemed(outbox,project,character,redeemed_units)?;}
    Ok(())
}
pub(crate) async fn redeem(resources:&Resources,identity:&Identity,id:&str)->Result<(),Error>{
    if !projects::participants::get(&resources.db,id,identity.char_id).await?.is_some_and(|p|p.progress>0){return Err(Error::NotFound)}
    let row=projects::instances::get(&resources.db,id).await?.ok_or(Error::NotFound)?;
    resources.policies.resolve(&row.namespace,&row.version)?;
    let ids=vec![row.id.clone()];let character=identity.char_id;
    let _market=infinity_economy::market::lock().await;
    resources.db.transaction::<_,_,Error,Outbox,_,_,_>(|tx,outbox|{
        let ids=ids.clone();Box::pin(async move{
            let rows=projects::instances::lock_sorted(tx,&ids).await?;
            let row=rows.first().ok_or(Error::NotFound)?;
            redeem_in(tx,outbox,row,character).await
        })
    },|(),outbox|std::future::ready(outbox::dispatch_world((),outbox,&resources.world).map_err(Error::from))).await
}
/// Retained payable liability is never refunded, even if nobody has claimed it yet.
pub(crate) async fn refund_in(tx:&(impl Executor+?Sized),outbox:&mut Outbox,id:&str)->Result<(),Error>{
    let project=projects::instances::get(tx,id).await?.ok_or(Error::NotFound)?;
    for pool in projects::pools::for_project(tx,id).await?{
        let amount=pool.reserved.checked_sub(pool.allocated).and_then(|v|v.checked_sub(pool.refunded)).ok_or(Error::Conflict)?;
        if amount.is_zero(){continue}
        if !projects::pools::refund(tx,id,pool.pool_index,pool.refunded,amount).await?{return Err(Error::Conflict)}
        infinity_economy::wallets::corp_credit(tx,outbox,project.corporation_id,pool.funding_key,amount).await?;
    }
    Ok(())
}
/// Membership adapter has already flushed producers outside locks and admitted this full UUID union.
pub(crate) async fn settle_departure_in(tx:&(impl Executor+?Sized),outbox:&mut Outbox,ids:&[String],character:i64)->Result<(),Error>{
    for row in projects::instances::lock_sorted(tx,ids).await?{redeem_in(tx,outbox,&row,character).await?;}
    Ok(())
}
