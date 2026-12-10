//! Authenticated skyhook views and lazy integer production settlement.
//! Mirrors skyhook Get/local/corporation requests. Uses live item authority and
//! retained resource packages, not a second cache. Theft discovery is public.
use std::sync::Arc;
use infinity_storage::{Executor,dao::{skyhooks,characters::ship}};
use infinity_service::{identity::Identity,call::{CallError,db_err}};
use crate::db::outbox::{Outbox,dispatch_world};
use crate::lua::content::sov_infrastructure::Definitions;
use super::{model::{Resources,Projection},authority,production,notices};
pub(crate) async fn visible(ex:&(impl Executor+?Sized),identity:Identity,row:&skyhooks::SkyhookRow)->Result<(),CallError> {
    let live=ship::current(ex,identity.char_id).await.map_err(db_err)?.ok_or_else(authority::refused)?;
    if live.corporation==row.corporation_id || live.system==Some(row.system_id) {Ok(())} else {Err(authority::refused())}
}
pub(crate) async fn project_in<X:Send>(ex:&(impl Executor+?Sized),outbox:&mut Outbox<X>,mut row:skyhooks::SkyhookRow,current:&Arc<Definitions>,now:i64)->Result<Projection,CallError> {
    let before=row.clone();
    row.alliance_id=infinity_storage::dao::alliances::live_corporation_alliance(ex,row.corporation_id).await.map_err(db_err)?.flatten();
    let changed=production::settle_in(ex,&mut row,now,current).await?;
    if !skyhooks::save(ex,&before,&row).await.map_err(db_err)? {return Err(authority::refused());}
    row.revision+=1;
    let stocks=skyhooks::stocks(ex,row.item_id).await.map_err(db_err)?;
    notices::changed(ex,outbox,&row,changed).await?;
    Ok(Projection {row,stocks,definitions:current.clone()})
}
pub(crate) async fn get(resources:Resources,identity:Identity,item:i64)->Result<Projection,CallError> {
    let (current,_admission)=production::mechanical_current()?;
    let now=infinity_core::time::filetime_now();
    let world=resources.world.clone();
    resources.db.transaction(move |tx,outbox:&mut Outbox| {let current=current.clone();Box::pin(async move {
        let row=skyhooks::lock(tx,item).await.map_err(db_err)?.ok_or_else(authority::not_found)?;
        visible(tx,identity,&row).await?;
        project_in(tx,outbox,row,&current,now).await
    })},|value,outbox|async move {dispatch_world(value,outbox,&world)}).await
}
pub(crate) async fn list(resources:Resources,identity:Identity,system:Option<i64>,corporation:Option<i64>)->Result<Vec<Projection>,CallError> {
    let live=ship::current(&resources.db,identity.char_id).await.map_err(db_err)?.ok_or_else(authority::refused)?;
    if corporation.is_some_and(|corp|corp!=live.corporation) || corporation.is_none() && (system.is_none() || system!=live.system) {return Err(authority::refused());}
    let rows=skyhooks::list(&resources.db,system,corporation).await.map_err(db_err)?;
    let mut result=Vec::with_capacity(rows.len());
    for row in rows {result.push(get(resources.clone(),identity,row.item_id).await?);}
    Ok(result)
}
pub(crate) async fn vulnerable(resources:Resources,system:Option<i64>)->Result<Vec<skyhooks::SkyhookRow>,CallError> {
    let now=infinity_core::time::filetime_now();
    Ok(skyhooks::list(&resources.db,system,None).await.map_err(db_err)?.into_iter().filter(|row|row.active && row.window_announced && row.window_end.is_some_and(|end|end>now)).collect())
}
/// Local capacity is present only for a live active orbital, not merely because
/// the planet has a resource definition. Skyhooks do not inherit Hub ownership.
pub(crate) async fn local_harvest(ex:&(impl Executor+?Sized),system:i64,definitions:&Definitions)->Result<(i64,i64),CallError> {
    let rows=skyhooks::list(ex,Some(system),None).await.map_err(db_err)?;
    let mut power=0_i64;let mut workforce=0_i64;
    for row in rows.iter().filter(|row|row.active) {
        if let Ok(index)=definitions.resources.planets.binary_search_by_key(&row.planet_id,|p|p.planet) {
            let planet=&definitions.resources.planets[index];
            power=power.checked_add(planet.power).ok_or_else(authority::refused)?;
            let consumed=crate::services::mercenary_dens::queries::workforce_consumption(ex,row.item_id,planet.workforce).await?;
            workforce=workforce.checked_add(planet.workforce-consumed).ok_or_else(authority::refused)?;
        }
    }
    Ok((power,workforce))
}
