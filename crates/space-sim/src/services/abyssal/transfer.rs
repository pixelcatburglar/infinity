//! Typed feature writes inside the existing World checkpoint transfer transaction.
//! Gate/deadline guards are durable; physical location, condition, ammunition and
//! session publication remain owned by the shared transfer kernel.
use std::sync::Arc;
use infinity_service::{call::{CallError, db_err}, identity::Identity};
use infinity_storage::{Executor, dao::abyssal::{members, runs, types::{MemberKey, Member}}};
use crate::{db::{Db, outbox::{Outbox,SourceKey}}, space::World};

#[derive(Clone)]
pub(crate) enum Operation {
    SoloDeploy(Arc<super::entry::PreparedDeployment>),
    Enter,
    Inner { room: i64, gate: i64 },
    Return { gate: i64 },
    Evacuate,
}
#[derive(Clone)]
pub(crate) struct Intent { pub key: MemberKey, pub operation: Operation }

impl Intent {
    pub(crate) fn is_evacuation(&self)->bool {matches!(self.operation,Operation::Evacuate)}
    pub(crate) fn arrival_key(&self)->Option<MemberKey> {
        if matches!(self.operation,Operation::Return{..}|Operation::Evacuate){return None}
        Some(MemberKey{revision:self.key.revision+1,..self.key})
    }
    pub(crate) async fn write_in<E: Send>(&self, ex: &(impl Executor + ?Sized), outbox: &mut Outbox<E>) -> Result<(), CallError> {
        let at = infinity_core::time::filetime_now();
        if let Operation::SoloDeploy(prepared) = &self.operation { super::entry::insert_in(ex,prepared).await?; }
        let changed = match &self.operation {
            Operation::SoloDeploy(_) | Operation::Enter => members::enter(ex,self.key,at).await,
            Operation::Inner { room,gate } => members::advance(ex,self.key,*room,*gate,at).await,
            Operation::Return { gate } => members::return_home(ex,self.key,*gate,at).await,
            Operation::Evacuate => members::evacuate(ex,self.key,at).await,
        }.map_err(db_err)?.ok_or_else(||super::refusal(match self.operation {
            Operation::Inner{..}|Operation::Return{..}=>super::ENTRANCE_CLOSED,
            _=>super::INVALID,
        }))?;
        if matches!(self.operation,Operation::Return { .. }) {
            let run = runs::get(ex,self.key.run_id).await.map_err(db_err)?.ok_or_else(|| super::refusal(super::INVALID))?;
            outbox.event_from(SourceKey::canonical("AbyssalRunCompleted",format!("{}/{}",run.run_id,changed.character_id),0),
                crate::lua::events::GameEvent::AbyssalRunCompleted { char_id: changed.character_id, run_id:run.run_id,
                    mode_id:run.mode_id,tier:run.tier,weather:run.weather,occurred_at:at });
        }
        Ok(())
    }
}

pub(crate) async fn execute(db: &Db, world: &Arc<World>, identity: &Identity, source: i64, destination: i64,
    position: infinity_core::vector::V3, intent: Intent) -> Result<Member,CallError> {
    Box::pin(async move {
    let key = intent.key;
    let closes_entrance=matches!(intent.operation,Operation::Inner{..});
    let mut suspect_on_return=false;
    let gate=match &intent.operation {
        Operation::SoloDeploy(prepared)=>Some((prepared.entrance_id,prepared.content.definitions.admission.transition_delay_ms)),
        Operation::Enter=>{
            let run=runs::get(db,key.run_id).await.map_err(db_err)?.ok_or_else(||super::refusal(super::INVALID))?;
            let content=crate::lua::retained_abyssal(&run.content_version,&run.content_digest)?;
            let entrance=infinity_storage::dao::abyssal::objects::list(db,key.run_id).await.map_err(db_err)?.into_iter()
                .find(|object|object.kind==infinity_storage::dao::abyssal::types::ObjectKind::Entrance).ok_or_else(||super::refusal(super::ENTRANCE_MISSING))?;
            Some((entrance.object_id,content.definitions.admission.transition_delay_ms))
        },
        Operation::Inner{gate,..}|Operation::Return{gate}=>{
            let run=runs::get(db,key.run_id).await.map_err(db_err)?.ok_or_else(||super::refusal(super::INVALID))?;
            let content=crate::lua::retained_abyssal(&run.content_version,&run.content_digest)?;
            if matches!(intent.operation,Operation::Return{..}){suspect_on_return=super::access::suspect(&content,world.sde(),destination,run.tier)?;}
            Some((*gate,content.definitions.admission.transition_delay_ms))
        },
        Operation::Evacuate=>None,
    };
    if let Some((gate,delay))=gate {
        super::notifications::departure(world,key.character_id,key.ship_id,source,destination,gate,closes_entrance,delay).await?;
    }
    crate::services::ship::transfer_abyssal(db,world,identity,source,destination,position,intent).await?;
    if suspect_on_return {
        crate::services::crimewatch::flag_suspect(world,key.character_id,crate::services::crimewatch::loot::suspect_deadline(infinity_core::time::filetime_now())).await;
    }
    let member = members::get(db,key.run_id,key.character_id).await.map_err(db_err)?
        .ok_or_else(|| CallError::Internal(anyhow::anyhow!("committed Abyss member missing")))?;
    let finished=member.state!=infinity_storage::dao::abyssal::types::MemberState::Inside;
    world.with(source, move |s| {
        if finished {
            if let Some(room)=&s.abyssal {super::notifications::finished(s,key.character_id,&room.content_id);}
        }
        if let Some(room) = &mut s.abyssal { room.residents.remove(&key.character_id); }
    }).await;
    if closes_entrance {
        let run=runs::get(db,key.run_id).await.map_err(db_err)?.ok_or_else(||super::refusal(super::INVALID))?;
        if let Some(entrance)=infinity_storage::dao::abyssal::objects::list(db,key.run_id).await.map_err(db_err)?.into_iter()
            .find(|object|object.kind==infinity_storage::dao::abyssal::types::ObjectKind::Entrance) {
            world.with(run.origin.system_id,move|s|s.publish_slim_field(entrance.object_id,"isAbyssGateOpen",Some(marshal::Value::Bool(false)))).await;
        }
    }
    if member.state == infinity_storage::dao::abyssal::types::MemberState::Inside {
        let revision=member.revision;
        if world.with(destination,move|s|s.combat_phase(key.ship_id)==Some(crate::space::combat::CombatPhase::Live)
            &&super::death::loss_key(s,key.ship_id).is_some_and(|actual|actual.revision==revision&&actual.run_id==key.run_id)).await!=Some(true) {
            return Err(super::refusal(super::INVALID))
        }
        let run = runs::get(db,key.run_id).await.map_err(db_err)?.ok_or_else(|| super::refusal(super::INVALID))?;
        super::encounter::activate(db,world,&run,member.room.ok_or_else(|| super::refusal(super::INVALID))?).await?;
        let publication = member.clone();
        world.with(destination, move |s| -> Result<(),CallError> {
            let generation = s.combat_membership_generation(publication.ship_id).ok_or_else(|| super::refusal(super::INVALID))?;
            if s.combat_phase(publication.ship_id)!=Some(crate::space::combat::CombatPhase::Live){return Err(super::refusal(super::INVALID))}
            let room = s.abyssal.as_mut().ok_or_else(|| super::refusal(super::INVALID))?;
            room.residents.insert(publication.character_id,crate::space::abyssal::Resident { member:publication,combat_generation:generation,transport:None });
            s.abyssal_arrivals.remove(&key.ship_id);
            crate::space::abyssal::receiver_enter(s,key.ship_id);
            super::notifications::ready(s,key.character_id);
            Ok(())
        }).await.ok_or_else(|| super::refusal(super::INVALID))??;
    } else {
        super::evacuation::finish_if_terminal(db,world,key.run_id).await?;
    }
    Ok(member)
    }).await
}
