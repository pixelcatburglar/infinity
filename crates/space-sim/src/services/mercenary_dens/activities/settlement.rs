//! Exactly-once economic settlement from committed required-target deaths.
//! Dungeon ledger proof, den evolution, reward and workforce share one commit.
//! Notification replay and client objective messages cannot award anything.
use infinity_service::call::{CallError,db_err};
use infinity_storage::{Executor,dao::{mercenary_den_activities as dao,mercenary_dens}};
use crate::db::outbox::Outbox;
use super::{Uuid,authority,notices,project};
use super::super::{production,evolution};
#[derive(Clone)]
pub(crate) struct Completion {
    prepared:production::Prepared,
    expected:dao::Row,
    parent:i64,
}
pub(crate) struct Locked {
    network:crate::services::workforce::network::Locked,
    before:mercenary_dens::Row,
    activity:dao::Row,
}
impl Completion {
    /// Prepare immutable policy and the network closure before acquiring locks.
    pub(crate) async fn prepare(db:&crate::db::Db,id:Uuid)->Result<Option<Self>,CallError> {
        let key=infinity_content::uuid_text::format(&id);
        let Some(expected)=dao::get(db,&key).await.map_err(db_err)? else {return Ok(None);};
        if expected.status!="started" {return Ok(None);}
        let Some(den)=mercenary_dens::get(db,expected.den_id).await.map_err(db_err)? else {return Ok(None);};
        let prepared=production::Prepared::prepare(db,&[expected.system_id]).await?;
        Ok(Some(Self{prepared,expected,parent:den.skyhook_id}))
    }
    /// Called before the death transaction's first checkpoint or item write.
    pub(crate) async fn lock_in(&self,ex:&(impl Executor+?Sized))->Result<Option<Locked>,CallError> {
        if !self.prepared.admit(ex,&[],&[],&[]).await? {return Err(authority::refused());}
        let network=self.prepared.prelock(ex).await?;
        infinity_storage::dao::skyhooks::lock(ex,self.parent).await.map_err(db_err)?;
        let Some(before)=mercenary_dens::lock(ex,self.expected.den_id).await.map_err(db_err)? else {return Ok(None);};
        let Some(activity)=dao::lock(ex,&self.expected.id).await.map_err(db_err)? else {return Ok(None);};
        if activity.status!="started" {return Ok(None);}
        Ok(Some(Locked{network,before,activity}))
    }
    /// The caller has journalled this real death and updated the instance ledger
    /// in this same transaction. Only the last required death can pass proof.
    pub(crate) async fn settle_in<E:Send>(&self,ex:&(impl Executor+?Sized),outbox:&mut Outbox<E>,locked:Locked,sde:&infinity_sde::Sde,at:i64)->Result<(),CallError> {
        let Locked{network,before,activity}=locked;
        let key=&activity.id;
        if !infinity_storage::dao::dungeon_instances::is_complete(ex,key).await.map_err(db_err)? {return Ok(());}
        if activity.expires_at<=at||before.orphaned {
            super::calendar::close_row(ex,outbox,&activity,at,if before.orphaned {"cancelled"} else {"expired"}).await?;
            return Ok(());
        }
        let mut row=before.clone();
        let changed=production::settle_locked(ex,outbox,&mut row,at,&self.prepared).await?;
        let maximum=self.prepared.current.stages.last().map_or(0,|s|s.maximum);
        let (development,anarchy,infomorphs)=(row.development,row.anarchy,row.infomorphs);
        if development>=maximum {row.infomorphs+=activity.infomorph_bonus;} else {
            row.development=(development+activity.development_impact).clamp(0,maximum);
        }
        row.anarchy=(anarchy+activity.anarchy_impact).clamp(0,maximum);
        row.anarchy_workforce_percent=evolution::stage(&self.prepared.current,row.anarchy).workforce_percent;
        let deltas=[row.development-development,row.anarchy-anarchy,row.infomorphs-infomorphs];
        if !dao::terminal(ex,key,"completed",at,deltas).await.map_err(db_err)? {return Err(authority::refused());}
        if !mercenary_dens::save(ex,&before,&row).await.map_err(db_err)? {return Err(authority::refused());}row.revision+=1;
        super::super::deadlines::schedule(ex,&row).await?;
        outbox.mercenary_den(row.clone(),self.prepared.current.clone());
        let projection=super::super::queries::project(ex,row,self.prepared.current.clone()).await?;
        super::super::notices::evolution(outbox,&projection)?;
        if changed {super::super::notices::definitions(outbox,&projection)?;}
        notices::completed(outbox,activity.owner_id,activity.den_id,project(&activity)?.id,deltas[0],deltas[1],deltas[2])?;
        super::calendar::job(ex,activity.den_id,activity.expires_at,Some(key)).await?;
        self.prepared.reconcile(network,ex,outbox,sde).await
    }
}
