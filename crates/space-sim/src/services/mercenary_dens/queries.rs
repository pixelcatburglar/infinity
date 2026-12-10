//! Owner-private den queries and committed workforce projections.
//! Mirrors mercenaryden GetAsOwner/GetAllOwned; non-owners are indistinguishable
//! from missing items. No corporation ownership is substituted for personal IDs.
use std::sync::Arc;
use infinity_storage::{Executor,dao::{mercenary_dens,skyhooks}};
use infinity_service::{identity::Identity,call::{CallError,db_err}};
use crate::{db::outbox::{Outbox,dispatch_world},lua::content::mercenary_dens::Policy};
use super::{model::{Resources,Projection},production,authority};
/// Authored workforce reductions use whole percent, matching the client definition.
const PERCENT:i128=100;
pub(crate) async fn owned(ex:&(impl Executor+?Sized),character:i64)->Result<Vec<i64>,CallError> {
    Ok(mercenary_dens::list(ex,None,Some(character)).await.map_err(db_err)?.into_iter().map(|r|r.item_id).collect())
}
pub(crate) async fn project(ex:&(impl Executor+?Sized),row:mercenary_dens::Row,definitions:Arc<Policy>)->Result<Projection,CallError> {
    project_with_resources(ex,row,definitions,&crate::services::skyhooks::production::current()?).await
}
pub(crate) async fn project_with_resources(ex:&(impl Executor+?Sized),row:mercenary_dens::Row,definitions:Arc<Policy>,resources:&Arc<crate::lua::content::sov_infrastructure::Definitions>)->Result<Projection,CallError> {
    let skyhook=skyhooks::read(ex,row.skyhook_id).await.map_err(db_err)?;
    let workforce_basis=resources.resources.planets.iter().find(|p|p.planet==row.planet_id).map_or(0,|p|p.workforce);
    let cargo_extraction_enabled=row.activation_at<=infinity_core::time::filetime_now() && row.reinforced_until.is_none();
    Ok(Projection {skyhook_owner:skyhook.map_or(0,|s|s.corporation_id),row,definitions,workforce_basis,cargo_extraction_enabled})
}
pub(crate) async fn owner(resources:Resources,identity:Identity,item:i64)->Result<Option<Projection>,CallError> {
    let Some(expected)=mercenary_dens::get(&resources.db,item).await.map_err(db_err)?.filter(|r|r.owner_id==identity.char_id) else {return Ok(None);};
    let prepared=production::Prepared::prepare(&resources.db,&[expected.system_id]).await?;
    let now=infinity_core::time::filetime_now();
    let sde=resources.sde.clone();let world=resources.world.clone();
    let result=resources.db.transaction(move |tx,outbox:&mut Outbox| {let prepared=prepared.clone();let sde=sde.clone();Box::pin(async move {
        if !prepared.admit(tx,&[],&[],&[identity.char_id]).await? {return Err(authority::refused());}
        let locked=prepared.prelock(tx).await?;
        skyhooks::lock(tx,expected.skyhook_id).await.map_err(db_err)?;
        let Some(before)=mercenary_dens::lock(tx,item).await.map_err(db_err)?.filter(|r|r.owner_id==identity.char_id) else {return Ok(None);};
        let mut row=before.clone();
        let changed=production::settle_locked(tx,outbox,&mut row,now,&prepared).await?;
        if !mercenary_dens::save(tx,&before,&row).await.map_err(db_err)? {return Err(authority::refused());}row.revision+=1;
        super::deadlines::schedule(tx,&row).await?;
        outbox.mercenary_den(row.clone(),prepared.current.clone());
        let projection=project(tx,row,prepared.current.clone()).await?;
        super::notices::evolution(outbox,&projection)?;
        if changed {super::notices::definitions(outbox,&projection)?;}
        prepared.reconcile(locked,tx,outbox,&sde).await?;
        Ok(Some(projection))
    })},|value,outbox|async move {dispatch_world(value,outbox,&world)}).await?;
    match result {
        Some(mut projection)=>{projection.cargo_extraction_enabled=super::components::extraction_enabled(&resources,&projection.row).await?;Ok(Some(projection))},
        None=>Ok(None),
    }
}
/// Persisted levels are settled at each durable stage deadline. This is the
/// single planetary workforce debit consumed by the existing network authority.
pub(crate) async fn workforce_consumption(ex:&(impl Executor+?Sized),skyhook:i64,basis:i64)->Result<i64,CallError> {
    let Some(row)=mercenary_dens::by_skyhook(ex,skyhook).await.map_err(db_err)? else {return Ok(0);};
    if !row.enabled || row.orphaned {return Ok(0);}
    Ok((i128::from(basis)*i128::from(row.anarchy_workforce_percent)/PERCENT) as i64)
}
