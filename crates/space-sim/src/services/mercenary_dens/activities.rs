//! Owner-private durable tactical offers and atomic instance admission.
//! Mirrors mercenaryden activity requests; frozen rows supply client attributes.
//! Combat completion is accepted only from the durable dungeon instance ledger.
use infinity_service::{identity::Identity,call::{CallError,db_err}};
use infinity_storage::dao::{mercenary_den_activities as dao,mercenary_dens};
use infinity_content::uuid_text;
use crate::db::outbox::{Outbox,dispatch_world};
use super::{model::Resources,authority};
pub(crate) mod notices;
mod calendar;
pub(crate) mod settlement;
pub(crate) use calendar::{registration,schedule,close_den_in};
pub(crate) type Uuid=[u8;infinity_core::consts::UUID_LEN];
pub(crate) use calendar::advance_in;
#[derive(Debug)]
pub(crate) enum Error {NotFound,Conflict,Forbidden,Internal(CallError)}
impl From<CallError> for Error {fn from(e:CallError)->Self {Self::Internal(e)}}
#[derive(Clone,Debug)]
pub(crate) struct Activity {
    pub id:Uuid,pub den_id:i64,pub owner_id:i64,pub system_id:i64,pub name_id:i64,
    pub description_id:i64,pub dungeon_id:i64,pub expires_at:i64,pub started:bool,
    pub development_impact:i64,pub anarchy_impact:i64,pub infomorph_bonus:i64,
}
fn project(r:&dao::Row)->Result<Activity,CallError> {
    let id=uuid_text::parse(&r.id,uuid_text::Case::Lowercase).ok_or_else(||db_err(anyhow::anyhow!("invalid persisted activity UUID")))?;
    Ok(Activity{id,den_id:r.den_id,owner_id:r.owner_id,system_id:r.system_id,name_id:r.name_id,description_id:r.description_id,dungeon_id:r.template_id,expires_at:r.expires_at,started:r.started_at.is_some(),development_impact:r.development_impact,anarchy_impact:r.anarchy_impact,infomorph_bonus:r.infomorph_bonus})
}
pub(crate) fn capacity()->Result<i64,Error> {Ok(crate::lua::current_mercenary_activities()?.capacity)}
pub(crate) async fn list_all(resources:Resources,identity:Identity)->Result<Vec<Activity>,Error> {
    let dens=mercenary_dens::list(&resources.db,None,Some(identity.char_id)).await.map_err(db_err)?;
    let mut result=Vec::new();
    for den in dens {result.extend(for_den(resources.clone(),identity,den.item_id).await?.0);}
    Ok(result)
}
pub(crate) async fn for_den(resources:Resources,identity:Identity,den:i64)->Result<(Vec<Activity>,i64),Error> {
    let row=mercenary_dens::get(&resources.db,den).await.map_err(db_err)?.filter(|r|r.owner_id==identity.char_id).ok_or(Error::NotFound)?;
    let now=infinity_core::time::filetime_now();let world=resources.world.clone();
    resources.db.transaction(|tx,outbox:&mut Outbox| {let expected=row.clone();Box::pin(async move {
        let Some(row)=mercenary_dens::lock(tx,den).await.map_err(db_err)? else {return Ok(None);};
        if row.owner_id!=expected.owner_id {return Ok(None);}
        let next=calendar::advance_in(tx,outbox,&row,now).await?;
        let rows=dao::list(tx,den).await.map_err(db_err)?;
        Ok(Some((rows.iter().map(project).collect::<Result<Vec<_>,_>>()?,next)))
    })},|value,outbox|async move {dispatch_world(value,outbox,&world)}).await?.ok_or(Error::NotFound)
}
pub(crate) async fn start(resources:Resources,identity:Identity,id:Uuid)->Result<Activity,Error> {
    let key=uuid_text::format(&id);
    let expected=dao::get(&resources.db,&key).await.map_err(db_err)?.filter(|r|r.owner_id==identity.char_id).ok_or(Error::NotFound)?;
    if expected.started_at.is_some() {return Err(Error::Conflict);}
    if identity.station_id.is_some()||identity.system_id!=Some(expected.system_id) {return Err(Error::Forbidden);}
    let ship=identity.ship_id.ok_or(Error::Forbidden)?;
    let parent=mercenary_dens::get(&resources.db,expected.den_id).await.map_err(db_err)?.ok_or(Error::NotFound)?.skyhook_id;
    let character=identity.char_id;
    let den_id=expected.den_id;
    if !resources.world.with(expected.system_id,move |s|s.pilot_ball(character).is_some_and(|b|b.id==ship)&&s.mercenary_den(den_id).is_some()).await.unwrap_or(false) {return Err(Error::Forbidden);}
    let _ship_guard=resources.world.lock_ship(ship).await;
    let now=infinity_core::time::filetime_now();let world=resources.world.clone();
    let position=crate::services::exploration::dungeons::instances::position(&resources.sde,expected.system_id);
    let result=resources.db.transaction(|tx,outbox:&mut Outbox| {let (key,expected)=(key.clone(),expected.clone());Box::pin(async move {
        let hook=infinity_storage::dao::skyhooks::lock(tx,parent).await.map_err(db_err)?;
        if hook.is_none_or(|r|!r.active||r.state=="destroyed") {return Ok(Err(Error::Forbidden));}
        let Some(den)=mercenary_dens::lock(tx,expected.den_id).await.map_err(db_err)? else {return Ok(Err(Error::NotFound));};
        let Some(row)=dao::lock(tx,&key).await.map_err(db_err)? else {return Ok(Err(Error::NotFound));};
        if row.owner_id!=character {return Ok(Err(Error::NotFound));}
        if row.started_at.is_some() {return Ok(Err(Error::Conflict));}
        let Some(current)=infinity_storage::dao::characters::ship::current(tx,character).await.map_err(db_err)? else {return Ok(Err(Error::Forbidden));};
        if !den.enabled||den.orphaned||den.reinforced_until.is_some()||row.status!="offered"||row.expires_at<=now||current.station.is_some()||current.system!=Some(row.system_id)||current.ship!=Some(ship) {return Ok(Err(Error::Forbidden));}
        let instance=crate::services::exploration::dungeons::instances::create_in(tx,id,character,row.system_id,row.template_id,&row.content_version,row.expires_at,position).await?;
        if !dao::start(tx,&key,now).await.map_err(db_err)? {return Err(authority::refused());}
        let mut row=row;row.started_at=Some(now);row.status="started".into();let activity=project(&row)?;
        notices::started(outbox,&activity)?;
        Ok(Ok((activity,instance)))
    })},|value,outbox|async move {dispatch_world(value,outbox,&world)}).await?;
    let (activity,instance)=result?;
    crate::services::exploration::dungeons::instances::publish(&resources.db,&resources.world,instance).await?;
    crate::scheduler::wake();Ok(activity)
}
