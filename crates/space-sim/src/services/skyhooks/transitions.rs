//! Real skyhook economic boundaries for Hub ownership and activation changes.
//! Hub lifecycle callers prepare retained definitions before organization/economy
//! locks, then settle under their existing transaction before changing the Hub.
//! Workforce revocation is reconciled after the original Hub or orbital write.
use infinity_storage::{Executor,dao::skyhooks};
use infinity_service::{identity::Identity,call::{CallError,db_err}};
use crate::db::outbox::{Outbox,dispatch_world};
use super::{model::Resources,production,authority};
pub struct Prepared {system:i64,production:Option<production::PreparedDefinitions>,network:crate::services::workforce::network::Prepared,definitions:Option<std::sync::Arc<crate::lua::content::sov_infrastructure::Definitions>>}
pub(crate) async fn prepare(ex:&(impl Executor+?Sized),system:i64)->Result<Prepared,CallError> {
    let production=production::prepare_system(ex,system).await?;
    let network=crate::services::workforce::network::Prepared::prepare(ex,&[system]).await?;
    let definitions=if production.is_some() || network.needs_resources(ex).await? {Some(production::current()?)} else {None};
    Ok(Prepared {system,production,network,definitions})
}
pub(crate) async fn prepare_claim(ex:&(impl Executor+?Sized),system:i64,alliance:i64)->Result<Prepared,CallError> {
    let mut prepared=prepare(ex,system).await?;
    prepared.network=prepared.network.include_alliance(ex,alliance).await?;
    if prepared.definitions.is_none() && prepared.network.needs_resources(ex).await? {
        prepared.definitions=Some(production::current()?);
    }
    Ok(prepared)
}
impl Prepared {
    pub(crate) async fn admit(&self,ex:&(impl Executor+?Sized),alliances:&[i64],corporations:&[i64],characters:&[i64])->Result<bool,CallError> {
        self.network.admit(ex,alliances,corporations,characters).await
    }
    pub(crate) async fn prelock(&self,ex:&(impl Executor+?Sized))->Result<crate::services::workforce::network::Locked,CallError> {
        self.network.prelock(ex).await
    }
    pub(crate) async fn reconcile<X:Send>(&self,ex:&(impl Executor+?Sized),outbox:&mut Outbox<X>,locked:crate::services::workforce::network::Locked,sde:&infinity_sde::Sde)->Result<(),CallError> {
        match &self.definitions {
            Some(definitions)=>locked.reconcile(ex,outbox,sde,definitions).await,
            None=>locked.reconcile_unfunded(ex,outbox,sde).await,
        }
    }
}
/// Multi-Hub governance uses one union, never one growing lock set per Hub.
pub(crate) async fn prelock_all(ex:&(impl Executor+?Sized),prepared:&[Prepared])->Result<crate::services::workforce::network::Locked,CallError> {
    crate::services::workforce::network::Prepared::merge(prepared.iter().map(|p|p.network.clone())).prelock(ex).await
}
pub(crate) async fn apply<X:Send>(ex:&(impl Executor+?Sized),outbox:&mut Outbox<X>,prepared:&Prepared,now:i64)->Result<(),CallError> {
    match &prepared.production {
        Some(production)=>production::apply_all(ex,outbox,production,now).await,
        None=>if skyhooks::list(ex,Some(prepared.system),None).await.map_err(db_err)?.is_empty() {Ok(())} else {Err(crate::services::sovereignty::stale_error())},
    }
}
pub(crate) async fn set_active(resources:Resources,identity:Identity,item:i64,active:bool)->Result<(),CallError> {
    let (current,_admission)=production::admitted_current()?;
    let now=infinity_core::time::filetime_now();
    let expected=skyhooks::read(&resources.db,item).await.map_err(db_err)?.ok_or_else(authority::not_found)?;
    let network=crate::services::workforce::network::Prepared::prepare(&resources.db,&[expected.system_id]).await?;
    let dens=crate::services::mercenary_dens::production::prepare_system(&resources.db,expected.system_id).await?;
    let sde=resources.sde.clone();
    let world=resources.world.clone();
    let publication=resources.db.transaction(move |tx,outbox:&mut Outbox| {let current=current.clone();let expected=expected.clone();let network=network.clone();let sde=sde.clone();let dens=dens.clone();Box::pin(async move {
        if let Some(dens)=&dens {dens.fence(tx).await?;}
        if !network.admit(tx,&[],&[expected.corporation_id],&[identity.char_id]).await? {return Err(authority::refused());}
        authority::manage(tx,identity.char_id,expected.corporation_id).await?;
        let locked=network.prelock(tx).await?;
        let before=skyhooks::lock(tx,item).await.map_err(db_err)?.ok_or_else(authority::not_found)?;
        if before.corporation_id!=expected.corporation_id || before.activation_at.is_some() || before.state=="deploying" || before.state=="armor_reinforce" {return Err(authority::refused());}
        let planet=current.resources.planets.iter().find(|p|p.planet==before.planet_id).ok_or_else(authority::refused)?;
        if !active && !planet.reagents.is_empty() {return Err(authority::refused());}
        let mut after=before.clone();let changed=production::settle_in(tx,&mut after,now,&current).await?;
        after.active=active;
        if let Some(dens)=&dens {crate::services::mercenary_dens::transitions::dependency(tx,outbox,item,active,false,now,dens).await?;}
        if !skyhooks::save(tx,&before,&after).await.map_err(db_err)? {return Err(authority::refused());}
        after.revision+=1;
        super::notices::changed(tx,outbox,&after,changed).await?;
        locked.reconcile(tx,outbox,&sde,&current).await?;
        Ok(after)
    })},|value,outbox|async move {dispatch_world(value,outbox,&world)}).await?;
    super::recovery::publish(&resources,&publication).await
}
