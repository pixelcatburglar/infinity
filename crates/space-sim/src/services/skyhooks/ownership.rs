//! Corporation transfer and the independent post-claim acquire/destroy actions.
//! Mirrors sovSvc cleanup and menuFunctions.TransferCorporationOwnership.
//! Uses canonical Hub claim time, physical items and journaled corporate wallets;
//! Hub loss itself never transfers or destroys a skyhook or personal den.
use infinity_storage::{Executor,dao::{skyhooks::{self,SkyhookRow},corporations::registry,alliances,characters::ship,sovereignty::systems,items}};
use infinity_service::{identity::Identity,call::{CallError,db_err}};
use infinity_core::{consts::{ACCOUNT_CASH,OWNER_SCC},isk::IskAmount};
use crate::{db::outbox::{Outbox,dispatch_world},lua};
use super::{model::Resources,authority,production};
/// appConst.refSkyhookClaimedBySovHubFee.
const CLAIM_JOURNAL:i32=184;
async fn physical_owner(ex:&(impl Executor+?Sized),row:&SkyhookRow,new_owner:i64)->Result<(),CallError> {
    let mut ids=vec![row.item_id];if let Some(silo)=row.silo_id {ids.push(silo);}ids.sort_unstable();
    for id in ids {
        let type_id=items::inventory::type_id(ex,id).await.map_err(db_err)?.ok_or_else(authority::refused)?;
        if !items::sovereignty::transfer_owner(ex,id,row.system_id,type_id,row.corporation_id,new_owner).await.map_err(db_err)? {return Err(authority::refused());}
    }
    Ok(())
}
pub(crate) async fn transfer(resources:Resources,identity:Identity,item:i64,old_corp:i64,new_corp:i64)->Result<(),CallError> {
    crate::services::crimewatch::law::owned(async move {
    if old_corp==new_corp || !infinity_service::corporation::is_player_corp(new_corp) {return Err(authority::refused());}
    let (definitions,_definitions_admission)=production::admitted_current()?;
    let now=infinity_core::time::filetime_now();
    let expected=skyhooks::read(&resources.db,item).await.map_err(db_err)?.ok_or_else(authority::refused)?;
    let den=crate::services::mercenary_dens::production::prepare_system(&resources.db,expected.system_id).await?;
    let network=crate::services::workforce::network::Prepared::prepare(&resources.db,&[expected.system_id]).await?;
    let receipt=crate::services::crimewatch::law::acknowledge(&resources.world,crate::space::targeting::next_generation(),&crate::space::combat::law::LawScope {characters:Vec::new(),corporations:vec![old_corp,new_corp],alliances:Vec::new(),war_owners:vec![old_corp,new_corp]}).await?;
    let attempt=receipt.attempt();
    let world=resources.world.clone();
    let sde=resources.sde.clone();
    let result=resources.db.transaction(move |tx,outbox:&mut Outbox| {let definitions=definitions.clone();let attempt=attempt.clone();let den=den.clone();let network=network.clone();let sde=sde.clone();outbox.law_attempt(attempt.clone());Box::pin(async move {
        if let Some(den)=&den {den.fence(tx).await?;}
        if !network.admit(tx,&[],&[old_corp,new_corp],&[identity.char_id]).await? {return Err(authority::refused());}
        let workforce=network.prelock(tx).await?;
        authority::manage(tx,identity.char_id,old_corp).await?;
        let corp=registry::corporation(tx,new_corp).await.map_err(db_err)?.ok_or_else(authority::refused)?;
        if corp.deleted {return Err(authority::refused());}
        let before=skyhooks::lock(tx,item).await.map_err(db_err)?.ok_or_else(authority::refused)?;
        let location=ship::current(tx,identity.char_id).await.map_err(db_err)?.ok_or_else(authority::refused)?;
        if before.corporation_id!=old_corp || location.corporation!=old_corp || location.system!=Some(before.system_id) {return Err(authority::refused());}
        attempt.mark_written();
        let mut after=before.clone();let changed=production::settle_in(tx,&mut after,now,&definitions).await?;
        physical_owner(tx,&before,new_corp).await?;
        after.corporation_id=new_corp;after.alliance_id=corp.alliance_id;after.take_acl=None;
        super::theft::clear(&mut after);
        if !skyhooks::save(tx,&before,&after).await.map_err(db_err)? {return Err(authority::refused());}
        after.revision+=1;
        super::notices::changed(tx,outbox,&before,false).await?;
        super::notices::changed(tx,outbox,&after,changed).await?;
        if let Some(den)=&den {crate::services::mercenary_dens::transitions::dependency(tx,outbox,item,after.active,false,now,den).await?;}
        workforce.reconcile(tx,outbox,&sde,&definitions).await?;
        Ok(after)
    })},|value,outbox|async move {dispatch_world(value,outbox,&world)}).await;
    if !receipt.prove(&resources.db,&resources.world).await {return Err(authority::refused());}
    let publication=result?;
    super::recovery::publish(&resources,&publication).await
    }).await
}
pub(crate) async fn acquire(resources:Resources,identity:Identity,ids:Vec<i64>,acl:Option<i64>)->Result<Vec<i64>,CallError> {
    cleanup(resources,identity,ids,Some(acl)).await
}
pub(crate) async fn destroy(resources:Resources,identity:Identity,ids:Vec<i64>)->Result<Vec<i64>,CallError> {
    cleanup(resources,identity,ids,None).await
}
/// `acquire` and `destroy` intentionally own separate transactions. A caller
/// cannot hold an implicit transaction open between the two RPCs.
async fn cleanup(resources:Resources,identity:Identity,mut ids:Vec<i64>,acquire:Option<Option<i64>>)->Result<Vec<i64>,CallError> {
    crate::services::crimewatch::law::owned(async move {
    let system=identity.system_id.ok_or_else(authority::refused)?;
    ids.sort_unstable();ids.dedup();
    let pin=lua::content_policy(lua::content::skyhooks::NAMESPACE)?;
    let policy=pin.skyhooks().cloned().ok_or_else(authority::refused)?;
    let definitions=production::current()?;
    let now=infinity_core::time::filetime_now();
    let mut corporations=vec![identity.corp_id];
    corporations.extend(skyhooks::list(&resources.db,Some(system),None).await.map_err(db_err)?.into_iter().filter(|row|ids.binary_search(&row.item_id).is_ok()).map(|row|row.corporation_id));
    corporations.sort_unstable();corporations.dedup();
    let receipt=crate::services::crimewatch::law::acknowledge(&resources.world,crate::space::targeting::next_generation(),&crate::space::combat::law::LawScope {characters:Vec::new(),corporations:corporations.clone(),alliances:Vec::new(),war_owners:corporations.clone()}).await?;
    let attempt=receipt.attempt();
    let network=crate::services::workforce::network::Prepared::prepare(&resources.db,&[system]).await?;
    let den=crate::services::mercenary_dens::production::prepare_system(&resources.db,system).await?;
    let _market=if acquire.is_some() {Some(infinity_economy::market::lock().await)} else {None};
    let _acl=infinity_social::access_groups::lock().await;
    let admission=lua::admit_content(&pin)?;
    let op_resources=resources.clone();let world=resources.world.clone();
    let result=resources.db.transaction(move |tx,outbox:&mut Outbox| {let ids=ids.clone();let policy=policy.clone();let definitions=definitions.clone();let resources=op_resources.clone();let _admission=&admission;let corporations=corporations.clone();let network=network.clone();let den=den.clone();let attempt=attempt.clone();outbox.law_attempt(attempt.clone());Box::pin(async move {
        if let Some(den)=&den {den.fence(tx).await?;}
        if !network.admit(tx,&[],&corporations,&[identity.char_id]).await? {return Err(authority::refused());}
        authority::manage(tx,identity.char_id,identity.corp_id).await?;
        if let Some(acl)=acquire {authority::acl(tx,identity.char_id,acl).await?;}
        let location=ship::current(tx,identity.char_id).await.map_err(db_err)?.ok_or_else(authority::refused)?;
        let workforce=network.prelock(tx).await?;
        let hub=systems::lock(tx,system).await.map_err(db_err)?;
        let alliance=alliances::live_corporation_alliance(tx,identity.corp_id).await.map_err(db_err)?.flatten();
        if location.corporation!=identity.corp_id || location.system!=Some(system) || hub.hub_item_id.is_none() || hub.claim_corporation_id!=Some(identity.corp_id) || hub.alliance_id.is_none() || hub.alliance_id!=alliance
            || !hub.claim_time.is_some_and(|claim|claim<=now && now-claim<infinity_core::time::filetime_ticks_from_seconds(policy.acquire_period_seconds)) {return Err(authority::refused());}
        let mut publications=Vec::new();
        for item in ids {
            let Some(before)=skyhooks::lock(tx,item).await.map_err(db_err)? else {continue;};
            if before.system_id!=system {continue;}
            if corporations.binary_search(&before.corporation_id).is_err() {return Err(authority::refused());}
            let owner_alliance=alliances::live_corporation_alliance(tx,before.corporation_id).await.map_err(db_err)?.flatten();
            if owner_alliance==hub.alliance_id {continue;}
            attempt.mark_written();
            let mut after=before.clone();
            if let Some(acl)=acquire {
                let changed=production::settle_in(tx,&mut after,now,&definitions).await?;
                let fee=IskAmount::from_whole_isk(i128::from(policy.acquire_fee_isk)).ok_or_else(authority::refused)?;
                infinity_economy::wallets::journal::debit(tx,outbox,infinity_economy::wallets::ownership::FinancialOwner{id:identity.corp_id,wallet_key:ACCOUNT_CASH},fee,&infinity_storage::dao::wallets::journal::Entry {actor_id:identity.char_id,entry_type_id:CLAIM_JOURNAL,owner_id1:identity.corp_id,owner_id2:OWNER_SCC,reference_id:item,created_at:now,description:"",market_transaction_id:None,order_id:None,side:0}).await?;
                physical_owner(tx,&before,identity.corp_id).await?;
                after.corporation_id=identity.corp_id;after.alliance_id=hub.alliance_id;after.take_acl=acl;
                super::theft::clear(&mut after);
                let settings=super::settings::defaults(item,&policy,acl);
                if !skyhooks::settings::save(tx,&settings).await.map_err(db_err)? || !skyhooks::save(tx,&before,&after).await.map_err(db_err)? {return Err(authority::refused());}
                after.revision+=1;
                super::notices::changed(tx,outbox,&before,false).await?;
                super::notices::changed(tx,outbox,&after,changed).await?;
                if let Some(den)=&den {crate::services::mercenary_dens::transitions::dependency(tx,outbox,item,after.active,false,now,den).await?;}
            } else {
                if let Some(den)=&den {crate::services::mercenary_dens::transitions::dependency(tx,outbox,item,false,true,now,den).await?;}
                super::combat::destroy_in(tx,outbox,&resources,&before,now,Some(identity.char_id)).await?;
                after.state="destroyed".to_owned();after.active=false;
            }
            publications.push(after);
        }
        workforce.reconcile(tx,outbox,&resources.sde,&definitions).await?;
        Ok(publications)
    })},|value,outbox|async move {dispatch_world(value,outbox,&world)}).await;
    if !receipt.prove(&resources.db,&resources.world).await {return Err(authority::refused());}
    let publications=result?;
    let mut processed=Vec::with_capacity(publications.len());
    for row in publications {processed.push(row.item_id);super::recovery::publish(&resources,&row).await?;}
    Ok(processed)
    }).await
}
