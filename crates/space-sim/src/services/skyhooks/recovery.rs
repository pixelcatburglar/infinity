//! Startup recovery and committed physical skyhook publication.
//! Mirrors initial orbital AddBalls and subsequent slim changes. Online links
//! are cancelled on restart, never completed by wall-clock catch-up. Economic
//! segments and calendar deadlines remain durable and use retained definitions.
use std::sync::Arc;
use crate::{db::{Db,outbox::{Outbox,dispatch_world}},space::{World,skyhooks::Prepared}};
use infinity_sde::Sde;
use infinity_service::call::{CallError,db_err};
use infinity_storage::dao::skyhooks::{self,SkyhookRow};
use super::{model::Resources,authority,production};

pub async fn restore(db:&Db,sde:&Arc<Sde>,world:&Arc<World>)->anyhow::Result<()> {
    let rows=skyhooks::list(db,None,None).await?;
    if rows.is_empty() {return Ok(());}
    let resources=Resources{db:db.clone(),sde:sde.clone(),world:world.clone()};
    let now=infinity_core::time::filetime_now();
    let (definitions,_admission)=production::mechanical_current().map_err(|e|anyhow::anyhow!("skyhook resource recovery: {e:?}"))?;
    for expected in rows {
        crate::lua::validate_retained_identity(crate::lua::content::skyhooks::NAMESPACE,&expected.content_version)
            .map_err(|e|anyhow::anyhow!("skyhook retained policy: {e:?}"))?;
        let network=crate::services::workforce::network::Prepared::prepare(db,&[expected.system_id]).await
            .map_err(|e|anyhow::anyhow!("skyhook network recovery: {e:?}"))?;
        db.transaction(|tx,outbox:&mut Outbox| {
            let (expected,definitions)=(expected.clone(),definitions.clone());
            let network=network.clone();let sde=sde.clone();
            Box::pin(async move {
                if !network.admit(tx,&[],&[],&[]).await? {return Err(authority::refused());}
                let workforce=network.prelock(tx).await?;
                let before=skyhooks::lock(tx,expected.item_id).await.map_err(db_err)?.ok_or_else(authority::refused)?;
                let mut row=before.clone();
                super::theft::clear(&mut row);
                let changed=production::settle_in(tx,&mut row,now,&definitions).await?;
                if !skyhooks::save(tx,&before,&row).await.map_err(db_err)? {return Err(authority::refused());}
                row.revision+=1;
                super::deadlines::schedule(tx,&row).await?;
                super::notices::changed_with_definitions(tx,outbox,&row,changed,&definitions).await?;
                workforce.reconcile(tx,outbox,&sde,&definitions).await?;
                Ok(())
            })
        },|value,outbox|async move {dispatch_world(value,outbox,world)}).await.map_err(|e:CallError|anyhow::anyhow!("skyhook recovery: {e:?}"))?;
        super::deadlines::advance(&resources,expected.item_id,now).await.map_err(|e|anyhow::anyhow!("skyhook calendar recovery: {e:?}"))?;
    }
    crate::scheduler::wake();
    Ok(())
}
/// Prepare while the loader holds its existing market/ColdScope exclusion.
pub(crate) async fn cold(world:&World,system:i64)->Result<Vec<Prepared>,CallError> {
    let mut prepared=Vec::new();
    for row in skyhooks::list(world.db(),Some(system),None).await.map_err(db_err)? {
        if row.state=="destroyed" {continue;}
        prepared.push(crate::space::skyhooks::prepare(world.db(),world.sde(),row).await?);
    }
    Ok(prepared)
}
pub(crate) async fn publish(resources:&Resources,row:&SkyhookRow)->Result<(),CallError> {
    let system=row.system_id;
    if resources.world.with(system,|_|()).await.is_none() {return Ok(());}
    if row.state=="destroyed" {
        let item=row.item_id;
        resources.world.with(system,move |actor|actor.remove_skyhook(item)).await;
        resources.world.converge_loss_debris(item).await.map_err(db_err)?;
        return Ok(());
    }
    let present={let item=row.item_id;resources.world.with(system,move |actor|actor.skyhook_row(item).is_some()).await.unwrap_or(false)};
    if present {
        let row=row.clone();
        resources.world.with(system,move |actor|actor.update_skyhook(row)).await;
        return Ok(());
    }
    let mut prepared=crate::space::skyhooks::prepare(&resources.db,&resources.sde,row.clone()).await?;
    let cold=crate::services::crimewatch::law::LawCold::acquire(&resources.world).await;
    prepared.bind_law(&resources.world,&cold).await?;
    resources.world.with(system,move |actor|prepared.install(actor)).await.ok_or_else(authority::refused)??;
    Ok(())
}

/// A lifecycle endpoint owns the same checkpoint gate as ordinary snapshots.
/// Cold endpoints borrow the loader's market/ColdScope exclusion: the loader
/// reads item conditions before actor registration, so LawCold alone is not
/// an exclusion for those reads. No ordinary hit or calendar query takes it.
pub(crate) struct Endpoint {
    world:Arc<World>,system:i64,item:i64,
    held:Option<(u64,Arc<crate::space::combat::ActorConditionSnapshot>)>,
    frame:Option<Arc<crate::space::snapshot::FactCheckpoint>>,
    _snapshot:Option<tokio::sync::OwnedMutexGuard<()>>,
    _cold:Option<infinity_economy::market::economy_lock::Guard>,
    pub condition:crate::services::combat::groups_health::Condition,
    pub last_hit:Option<i64>,
}
impl Drop for Endpoint {
    fn drop(&mut self) {
        if let Some((token,snapshot))=self.held.take() {
            let (item,generation)=(self.item,snapshot.generation);
            self.world.post(self.system,move |s| {s.cancel_combat_transition(item,token,generation);});
        }
    }
}
impl Endpoint {
    pub(crate) async fn acquire(resources:&Resources,row:&SkyhookRow)->Result<Self,CallError> {
        let (system,item,revision)=(row.system_id,row.item_id,row.revision);
        let mut cold_guard=None;
        if resources.world.with(system,|_|()).await.is_none() {
            let market=infinity_economy::market::lock().await;
            match crate::services::inventory::reachability::ColdScope::new(&resources.world,system,&market) {
                Ok(scope)=>{drop(scope);cold_guard=Some(market);}
                Err(error)=>{
                    drop(market);
                    if resources.world.with(system,|_|()).await.is_none() {return Err(error);}
                }
            }
        }
        if cold_guard.is_some() {
            let fit=crate::services::fit::Fit::for_space_type(resources.sde.clone(),infinity_sde::space_components::skyhooks::TYPE_SKYHOOK,Vec::new());
            let condition=crate::services::combat::prepare_condition_with_fit(&resources.db,item,&fit.dogma).await?.into_condition();
            return Ok(Self{world:resources.world.clone(),system,item,held:None,frame:None,_snapshot:None,_cold:cold_guard,condition,last_hit:None});
        }
        let gate=resources.world.lock_condition_snapshot(system).await.map_err(db_err)?;
        let capture=resources.world.with(system,move |s| {
            if s.skyhook_row(item).is_none_or(|current|current.revision!=revision) {return None;}
            let last_hit=s.skyhook_last_hit(item);
            let frame=crate::space::snapshot::capture_fact_checkpoint(s).ok()?;
            let (token,snapshot)=s.begin_combat_transition(item)?;
            Some((token,snapshot,last_hit,frame))
        }).await.flatten().ok_or_else(authority::refused)?;
        let condition=capture.1.single().cloned().ok_or_else(authority::refused)?;
        Ok(Self{world:resources.world.clone(),system,item,held:Some((capture.0,Arc::new(capture.1))),frame:capture.3,_snapshot:Some(gate),_cold:None,condition,last_hit:capture.2})
    }
    /// Only immutable checkpoint data crosses the transaction retry boundary.
    /// The endpoint alone retains its token, gates and publication authority.
    pub(crate) fn checkpoint(&self)->Checkpoint {
        Checkpoint{system:self.system,item:self.item,snapshot:self.held.as_ref().map(|(_,snapshot)|snapshot.clone()),
            frame:self.frame.clone(),hp:[self.condition.now[0],self.condition.stats.max[1]-self.condition.now[1],self.condition.stats.max[2]-self.condition.now[2]],
            max_shield:self.condition.stats.max[0]}
    }
    pub(crate) async fn publish(mut self,row:SkyhookRow)->Result<(),CallError> {
        if let Some((token,snapshot))=self.held.take() {
            let (item,generation,revision)=(self.item,snapshot.generation,snapshot.revision);
            let installed=self.world.with(self.system,move |s| {
                let valid=s.combat_condition_snapshot(item).is_some_and(|current|current.generation==generation&&current.revision==revision);
                if !valid {s.cancel_combat_transition(item,token,generation);return false;}
                if !s.cancel_combat_transition(item,token,generation) {return false;}
                s.update_skyhook(row);
                true
            }).await.unwrap_or(false);
            if !installed {return Err(authority::refused());}
        }
        Ok(())
    }
}

#[derive(Clone)]
pub(crate) struct Checkpoint {
    system:i64,item:i64,
    snapshot:Option<Arc<crate::space::combat::ActorConditionSnapshot>>,
    frame:Option<Arc<crate::space::snapshot::FactCheckpoint>>,
    hp:[f64;3],max_shield:f64,
}
impl Checkpoint {
    pub(super) fn source_corporations(&self)->Vec<i64> {
        crate::services::projects::progress::frame_corporations(self.frame.as_deref())
    }
    pub(super) fn source_actors(&self)->Vec<i64> {
        crate::services::projects::progress::frame_actors(self.frame.as_deref())
    }
    /// Clean snapshots are intentionally omitted by the shared dirty writer.
    /// Repairs instead persist the complete three-attribute endpoint.
    pub(crate) async fn persist<X:Send>(&self,ex:&(impl infinity_storage::Executor+?Sized),outbox:&mut Outbox<X>,repair:bool,at:i64)->Result<(),CallError> {
        if let Some(snapshot)=&self.snapshot {
            let written=crate::services::combat::checkpoint_conditions_in(ex,outbox,self.system,std::slice::from_ref(snapshot.as_ref()),self.frame.as_deref()).await?;
            if snapshot.revision!=snapshot.saved_revision&&!written.singles.contains(&self.item) {return Err(authority::refused());}
            if !repair {return Ok(());}
        }
        let hp=if repair {[self.max_shield,0.0,0.0]}else{self.hp};
        let written=infinity_storage::dao::items::dogma::save_conditions(ex,self.system,
            &[infinity_core::consts::dogma::ATTR_SHIELD_CHARGE,infinity_core::consts::dogma::ATTR_ARMOR_DAMAGE,infinity_core::consts::dogma::ATTR_HULL_DAMAGE],
            &[(self.item,hp,at)]).await.map_err(db_err)?;
        if written!=[self.item] {return Err(authority::refused());}
        Ok(())
    }
}
