//! Orbital reinforcement preference, optional standing taxes and extraction ACL.
//! Mirrors orbitalConfiguration.py; configuration is persisted atomically with
//! its parent skyhook. Changing the preferred hour never resamples a window.
use infinity_storage::dao::{skyhooks::{self,SettingsRow},corporations::registry,alliances};
use infinity_service::{identity::Identity,call::{CallError,db_err}};
use crate::db::outbox::{Outbox,dispatch_world};
use super::{model::Resources,authority};
/// The orbital UI's UTC reinforcement-hour domain.
const HOURS:i64=24;
/// Corporation standing bands from the orbital configuration consumer.
const STANDING_HIGH:f64=5.0;
const STANDING_GOOD:f64=0.01;
const STANDING_BAD:f64=-0.01;
const STANDING_HORRIBLE:f64=-5.0;
pub(crate) async fn get(resources:Resources,identity:Identity,item:i64)->Result<SettingsRow,CallError> {
    let row=skyhooks::read(&resources.db,item).await.map_err(db_err)?.ok_or_else(authority::refused)?;
    authority::manage(&resources.db,identity.char_id,row.corporation_id).await?;
    skyhooks::settings::read(&resources.db,item).await.map_err(db_err)?.ok_or_else(authority::refused)
}
pub(crate) async fn update(resources:Resources,identity:Identity,item:i64,settings:SettingsRow)->Result<(),CallError> {
    if settings.item_id!=item || !(0..HOURS).contains(&settings.reinforce_hour) || !settings.standing.is_finite() || !(-10.0..=10.0).contains(&settings.standing)
        || settings.tax_rates.iter().flatten().any(|tax|!tax.is_finite() || !(0.0..=1.0).contains(tax)) {return Err(authority::refused());}
    let pin=crate::lua::content_policy(crate::lua::content::skyhooks::NAMESPACE)?;
    let _admission=crate::lua::admit_content(&pin)?;
    let _acl=infinity_social::access_groups::lock().await;
    let expected=skyhooks::read(&resources.db,item).await.map_err(db_err)?.ok_or_else(authority::refused)?;
    let world=resources.world.clone();
    resources.db.transaction(move |tx,outbox:&mut Outbox| {let settings=settings.clone();let expected=expected.clone();Box::pin(async move {
        if !registry::lock_admission(tx,&[],&[expected.corporation_id],&[identity.char_id]).await.map_err(db_err)? {return Err(authority::refused());}
        authority::manage(tx,identity.char_id,expected.corporation_id).await?;
        authority::acl(tx,identity.char_id,settings.take_acl).await?;
        let before=skyhooks::lock(tx,item).await.map_err(db_err)?.ok_or_else(authority::refused)?;
        if before.corporation_id!=expected.corporation_id {return Err(authority::refused());}
        let mut after=before.clone();after.take_acl=settings.take_acl;
        if !skyhooks::settings::save(tx,&settings).await.map_err(db_err)? || !skyhooks::save(tx,&before,&after).await.map_err(db_err)? {return Err(authority::refused());}
        after.revision+=1;
        super::notices::changed(tx,outbox,&after,false).await?;
        Ok(())
    })},|value,outbox|async move {dispatch_world(value,outbox,&world)}).await
}
pub(crate) async fn tax(resources:Resources,identity:Identity,item:i64)->Result<Option<f64>,CallError> {
    let row=skyhooks::read(&resources.db,item).await.map_err(db_err)?.ok_or_else(authority::refused)?;
    let settings=skyhooks::settings::read(&resources.db,item).await.map_err(db_err)?.ok_or_else(authority::refused)?;
    let corporation=registry::character_corp(&resources.db,identity.char_id).await.map_err(db_err)?.ok_or_else(authority::refused)?;
    if corporation==row.corporation_id {return Ok(settings.tax_rates[0]);}
    let alliance=alliances::live_corporation_alliance(&resources.db,corporation).await.map_err(db_err)?.flatten();
    let owner_alliance=alliances::live_corporation_alliance(&resources.db,row.corporation_id).await.map_err(db_err)?.flatten();
    if settings.allow_alliance && alliance.is_some() && alliance==owner_alliance {return Ok(settings.tax_rates[1]);}
    if !settings.allow_standings {return Ok(None);}
    let contacts=infinity_storage::dao::orgs::contacts(&resources.db,row.corporation_id).await.map_err(db_err)?;
    let standing=[Some(identity.char_id),Some(corporation),alliance].into_iter().flatten()
        .find_map(|id|contacts.iter().find(|contact|contact.id==id).map(|contact|contact.relationship)).unwrap_or(0.0);
    if standing<settings.standing {return Ok(None);}
    let index=if standing<=STANDING_HORRIBLE {2} else if standing<STANDING_BAD {3} else if standing>=STANDING_HIGH {6} else if standing>=STANDING_GOOD {5} else {4};
    Ok(settings.tax_rates[index])
}
pub(crate) fn defaults(item:i64,policy:&crate::lua::content::skyhooks::Policy,take_acl:Option<i64>)->SettingsRow {
    SettingsRow {item_id:item,reinforce_hour:i64::from(policy.default_reinforce_hour),tax_rates:[Some(policy.default_tax);7],standing:policy.default_standing,allow_alliance:false,allow_standings:false,take_acl}
}
