//! Cold recovery and committed publication of personal mercenary dens.
//! Mirrors mercenaryDen AddBalls/slim/removal consumers. Durable calendar work
//! is settled at startup; no elapsed offline combat or invented repair is run.
use std::sync::Arc;
use infinity_service::call::{CallError,db_err};
use infinity_storage::dao::mercenary_dens::{self,Row};
use crate::{db::{Db,outbox::Outbox},space::World};
use super::{model::Resources,authority::refused};

pub async fn recover_all(db:&Db,sde:&Arc<infinity_sde::Sde>,world:&Arc<World>)->anyhow::Result<()> {
    let resources=Resources{db:db.clone(),sde:sde.clone(),world:world.clone()};
    let now=infinity_core::time::filetime_now();
    for row in mercenary_dens::list(db,None,None).await? {
        super::deadlines::advance(&resources,row.item_id,now).await.map_err(|error|anyhow::anyhow!("mercenary den recovery: {error:?}"))?;
    }
    crate::scheduler::wake();Ok(())
}
pub(crate) async fn cold(world:&World,system:i64)->Result<Vec<crate::space::mercenary_dens::Prepared>,CallError> {
    let mut result=Vec::new();
    for row in mercenary_dens::list(world.db(),Some(system),None).await.map_err(db_err)? {
        result.push(crate::space::mercenary_dens::prepare(world.db(),world.sde(),row).await?);
    }
    Ok(result)
}
pub(crate) async fn publish(resources:&Resources,row:&Row)->Result<(),CallError> {
    let (system,item)=(row.system_id,row.item_id);
    let Some(present)=resources.world.with(system,move |s|s.mercenary_den(item).is_some()).await else {return Ok(());};
    if present {
        let policy=crate::lua::retained_mercenary_dens(&row.content_version)?;
        let row=row.clone();resources.world.with(system,move |s| {s.set_mercenary_den_policy(item,policy);s.update_mercenary_den(row);}).await;return Ok(());
    }
    let mut prepared=crate::space::mercenary_dens::prepare(&resources.db,&resources.sde,row.clone()).await?;
    let cold=crate::services::crimewatch::law::LawCold::acquire(&resources.world).await;
    prepared.bind_law(&resources.world,&cold).await?;
    resources.world.with(system,move |s|prepared.install(s)).await.ok_or_else(refused)??;Ok(())
}

/// A one-off transaction fences the same condition revision as ordinary combat
/// checkpoints. Unlike orbital repair endpoints this never overwrites HP.
pub(crate) struct Endpoint {
    world:Arc<World>,system:i64,item:i64,token:u64,
    snapshot:Arc<crate::space::combat::ActorConditionSnapshot>,
    frame:Option<Arc<crate::space::snapshot::FactCheckpoint>>,
    _gate:Option<tokio::sync::OwnedMutexGuard<()>>,
    pub(crate) condition:crate::services::combat::groups_health::Condition,
}
impl Drop for Endpoint {
    fn drop(&mut self) {
        let (item,token,generation)=(self.item,self.token,self.snapshot.generation);
        self.world.post(self.system,move |s|{s.cancel_combat_transition(item,token,generation);});
    }
}
impl Endpoint {
    pub(crate) async fn acquire(resources:&Resources,row:&Row)->Result<Self,CallError> {
        let gate=Some(resources.world.lock_condition_snapshot(row.system_id).await.map_err(db_err)?);
        Self::capture(resources,row,gate).await
    }
    /// LoadedHolds already owns this system's snapshot gate.
    pub(crate) async fn acquire_held(resources:&Resources,row:&Row)->Result<Self,CallError> {
        Self::capture(resources,row,None).await
    }
    async fn capture(resources:&Resources,row:&Row,gate:Option<tokio::sync::OwnedMutexGuard<()>>)->Result<Self,CallError> {
        let (system,item)=(row.system_id,row.item_id);
        let (token,snapshot,frame)=resources.world.with(system,move |s| {
            if s.mercenary_den(item).is_none() {return None;}
            let frame=crate::space::snapshot::capture_fact_checkpoint(s).ok()?;
            let (token,snapshot)=s.begin_combat_transition(item)?;
            Some((token,snapshot,frame))
        }).await.flatten().ok_or_else(refused)?;
        let condition=snapshot.single().cloned().ok_or_else(refused)?;
        Ok(Self{world:resources.world.clone(),system,item,token,snapshot:Arc::new(snapshot),frame,_gate:gate,condition})
    }
    pub(crate) fn checkpoint(&self)->Checkpoint {Checkpoint{system:self.system,item:self.item,snapshot:self.snapshot.clone(),frame:self.frame.clone()}}
    pub(crate) async fn publish(self,row:Row)->Result<(),CallError> {
        let (item,token,generation,revision)=(self.item,self.token,self.snapshot.generation,self.snapshot.revision);
        let installed=self.world.with(self.system,move |s| {
            let valid=s.combat_condition_snapshot(item).is_some_and(|current|current.generation==generation&&current.revision==revision);
            if !valid||!s.cancel_combat_transition(item,token,generation) {return false;}
            s.update_mercenary_den(row);true
        }).await.unwrap_or(false);
        if installed {Ok(())}else{Err(refused())}
    }
}
#[derive(Clone)]
pub(crate) struct Checkpoint {system:i64,item:i64,snapshot:Arc<crate::space::combat::ActorConditionSnapshot>,frame:Option<Arc<crate::space::snapshot::FactCheckpoint>>}
impl Checkpoint {
    pub(super) fn source_corporations(&self)->Vec<i64> {
        crate::services::projects::progress::frame_corporations(self.frame.as_deref())
    }
    pub(super) fn source_actors(&self)->Vec<i64> {
        crate::services::projects::progress::frame_actors(self.frame.as_deref())
    }
    pub(crate) async fn persist<X:Send>(&self,ex:&(impl infinity_storage::Executor+?Sized),outbox:&mut Outbox<X>)->Result<(),CallError> {
        let written=crate::services::combat::checkpoint_conditions_in(ex,outbox,self.system,std::slice::from_ref(self.snapshot.as_ref()),self.frame.as_deref()).await?;
        if self.snapshot.revision!=self.snapshot.saved_revision&&!written.singles.contains(&self.item) {return Err(refused());}
        Ok(())
    }
}
