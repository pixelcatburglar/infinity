//! Mercenary den manual and dependency transitions at settled boundaries.
//! Mirrors GM evolution requests and skyhook lifecycle changes. Personal owner
//! and existing stock survive dependency loss; permanent loss cancels admission.
use infinity_storage::{Executor,dao::mercenary_dens};
use infinity_service::{identity::Identity,call::{CallError,db_err}};
use crate::db::outbox::{Outbox,dispatch_world};
use super::{model::{Resources,Projection},production,authority};
fn pause(row:&mut mercenary_dens::Row,now:i64) {
    let evolution=!row.enabled || row.orphaned || row.reinforced_until.is_some();
    let production=!row.enabled || row.orphaned;
    if evolution {row.evolution_paused_at.get_or_insert(now);} else {row.evolution_paused_at=None;}
    if production {row.production_paused_at.get_or_insert(now);} else {row.production_paused_at=None;}
    row.development_at=now;row.anarchy_at=now;row.production_at=now;
}
pub(crate) fn set_enabled(row:&mut mercenary_dens::Row,enabled:bool,now:i64) {row.enabled=enabled && !row.orphaned && now>=row.activation_at;pause(row,now);}
pub(crate) fn set_reinforced(row:&mut mercenary_dens::Row,until:Option<i64>,now:i64) {
    if until.is_some() {row.reinforced=true;}row.reinforced_until=until;pause(row,now);
}
pub(crate) async fn modify(resources:Resources,identity:Identity,item:i64,development:Option<i64>,anarchy:Option<i64>)->Result<Projection,CallError> {
    let expected=mercenary_dens::get(&resources.db,item).await.map_err(db_err)?.ok_or_else(authority::not_found)?;
    let prepared=production::Prepared::prepare(&resources.db,&[expected.system_id]).await?;
    let maximum=prepared.current.stages.last().map_or(0,|s|s.maximum);
    if development.into_iter().chain(anarchy).any(|level|level<0 || level>maximum) {return Err(authority::refused());}
    let now=infinity_core::time::filetime_now();let sde=resources.sde.clone();let world=resources.world.clone();
    resources.db.transaction(move |tx,outbox:&mut Outbox| {let prepared=prepared.clone();let sde=sde.clone();Box::pin(async move {
        if !prepared.admit(tx,&[],&[],&[identity.char_id]).await? {return Err(authority::refused());}
        authority::gm(tx,identity.char_id).await?;
        let locked=prepared.prelock(tx).await?;
        infinity_storage::dao::skyhooks::lock(tx,expected.skyhook_id).await.map_err(db_err)?;
        let before=mercenary_dens::lock(tx,item).await.map_err(db_err)?.ok_or_else(authority::not_found)?;
        let mut row=before.clone();let changed=production::settle_locked(tx,outbox,&mut row,now,&prepared).await?;
        if let Some(level)=development {row.development=level;}
        if let Some(level)=anarchy {row.anarchy=level;}
        row.anarchy_workforce_percent=super::evolution::stage(&prepared.current,row.anarchy).workforce_percent;
        if !mercenary_dens::save(tx,&before,&row).await.map_err(db_err)? {return Err(authority::refused());}row.revision+=1;
        super::deadlines::schedule(tx,&row).await?;
        outbox.mercenary_den(row.clone(),prepared.current.clone());
        let projection=super::queries::project(tx,row,prepared.current.clone()).await?;
        super::notices::evolution(outbox,&projection)?;
        if changed {super::notices::definitions(outbox,&projection)?;}
        prepared.reconcile(locked,tx,outbox,&sde).await?;
        Ok(projection)
    })},|value,outbox|async move {dispatch_world(value,outbox,&world)}).await
}
/// Called after the skyhook lock and before its status is written/deleted.
/// Caller already prelocked the workforce closure and reconciles after its write.
pub(crate) async fn dependency<X:Send>(ex:&(impl Executor+?Sized),outbox:&mut Outbox<X>,skyhook:i64,active:bool,permanent:bool,now:i64,prepared:&production::Prepared)->Result<(),CallError> {
    let Some(expected)=mercenary_dens::by_skyhook(ex,skyhook).await.map_err(db_err)? else {return Ok(());};
    let before=mercenary_dens::lock(ex,expected.item_id).await.map_err(db_err)?.ok_or_else(authority::not_found)?;
    let mut row=before.clone();let changed=production::settle_locked(ex,outbox,&mut row,now,prepared).await?;
    if permanent {super::activities::close_den_in(ex,outbox,row.item_id,now).await?;} else {
        super::activities::advance_in(ex,outbox,&row,now).await?;
    }
    if permanent {row.orphaned=true;}
    set_enabled(&mut row,active,now);
    if !mercenary_dens::save(ex,&before,&row).await.map_err(db_err)? {return Err(authority::refused());}row.revision+=1;
    super::deadlines::schedule(ex,&row).await?;
    outbox.mercenary_den(row.clone(),prepared.current.clone());
    let projection=super::queries::project(ex,row,prepared.current.clone()).await?;
    super::notices::evolution(outbox,&projection)?;
    if changed {super::notices::definitions(outbox,&projection)?;}
    Ok(())
}
