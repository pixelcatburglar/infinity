//! Planned and crash evacuation, never combat-wave restoration.
//! Startup runs before listeners or reserved-room cold loading. Durable surviving
//! hulls return with their persisted condition and inventory; live shutdown uses
//! the same checkpoint transfer as a gate. Terminal actors retire before leases.
use std::sync::Arc;
use infinity_service::{call::{CallError,db_err},identity::Identity};
use infinity_storage::dao::{abyssal::{runs,members,rooms,leases,objects,types::{RunState,MemberState}},characters::ship as character,items::{ship as item,loading::{load_items,ItemQuery}}};
use crate::{db::{Db,outbox::Outbox},space::World};

pub async fn startup(db:&Db,world:&Arc<World>)->Result<(),CallError> {
    evacuate_all(db,world,true).await
}
pub async fn shutdown(db:&Db,world:&Arc<World>)->Result<(),CallError> {
    let _admission=super::entry::close_admission().await;
    evacuate_all(db,world,false).await
}

async fn evacuate_all(db:&Db,world:&Arc<World>,cold:bool)->Result<(),CallError> {
    for run in runs::active(db).await.map_err(db_err)? {
        let run_id=run.run_id;
        if matches!(run.state,RunState::Open|RunState::Running) {
            db.transaction(|tx,_:&mut()|Box::pin(async move{
                if let Some(locked)=runs::lock(tx,run_id).await.map_err(db_err)? {
                    if matches!(locked.state,RunState::Open|RunState::Running)
                        && !runs::begin_evacuation(tx,run_id,locked.generation,locked.revision,infinity_core::time::filetime_now()).await.map_err(db_err)? {
                        return Err(super::refusal(super::INVALID));
                    }
                }
                Ok(())
            }),|(),()|async{Ok(())}).await?;
        }
        let room_rows=rooms::list(db,run_id).await.map_err(db_err)?;
        for member in members::list(db,run_id).await.map_err(db_err)?.into_iter().filter(|member|member.state==MemberState::Inside) {
            let source=room_rows.iter().find(|room|Some(room.room)==member.room).ok_or_else(||super::refusal(super::INVALID))?.system_id;
            let position=[run.origin.x,run.origin.y,run.origin.z];
            let intent=super::transfer::Intent{key:member.key(),operation:super::transfer::Operation::Evacuate};
            if cold || !world.is_running(source) {
                world.require_cold_system(source).map_err(CallError::Internal)?;
                let map=world.sde().map.system(run.origin.system_id).ok_or_else(||super::refusal(super::INVALID))?;
                let constellation=map.constellation_id.ok_or_else(||super::refusal(super::INVALID))?;
                let region=map.region_id.ok_or_else(||super::refusal(super::INVALID))?;
                db.transaction(|tx,outbox:&mut Outbox| {let intent=intent.clone();Box::pin(async move{
                    if !character::lock_location(tx,member.character_id,None,member.ship_id,None,source).await.map_err(db_err)? {return Err(super::refusal(super::INVALID))}
                    intent.write_in(tx,outbox).await?;
                    if item::lock_owned_at(tx,member.ship_id,member.character_id,source,0).await.map_err(db_err)?.is_none(){return Err(super::refusal(super::INVALID))}
                    if item::position(tx,member.ship_id,run.origin.system_id,position).await.map_err(db_err)?!=1
                        || !character::relocate(tx,member.character_id,member.ship_id,None,source,None,run.origin.system_id,constellation,region).await.map_err(db_err)? {return Err(super::refusal(super::INVALID))}
                    Ok(())
                })},|(),outbox|async move{crate::db::outbox::dispatch_world((),outbox,world)}).await?;
            }else{
                let identity=Identity{char_id:member.character_id,ship_id:Some(member.ship_id),corp_id:0,station_id:None,system_id:Some(source)};
                if let Err(err)=super::transfer::execute(db,world,&identity,source,run.origin.system_id,position,intent).await {
                    if members::get(db,run_id,member.character_id).await.map_err(db_err)?
                        .is_none_or(|current|current.state==MemberState::Inside) {return Err(err)}
                }
            }
        }
        finish_if_terminal(db,world,run_id).await?;
    }
    Ok(())
}

pub(crate) async fn finish_if_terminal(db:&Db,world:&Arc<World>,run_id:i64)->Result<(),CallError> {
    let Some(run)=db.transaction(|tx,_:&mut()|Box::pin(async move{
        let Some(locked)=runs::lock(tx,run_id).await.map_err(db_err)? else{return Ok::<_,CallError>(None)};
        let list=members::list(tx,run_id).await.map_err(db_err)?;
        // An unused open co-op trace still authorizes entry until its own expiry.
        if list.iter().any(|member|member.state==MemberState::Inside)
            || locked.state==RunState::Open&&locked.entrance_open {return Ok(None)}
        if matches!(locked.state,RunState::Open|RunState::Running|RunState::Evacuating) {
            let terminal=if list.iter().any(|member|member.state==MemberState::Evacuated){RunState::Evacuated}
                else if list.iter().any(|member|member.state==MemberState::Returned){RunState::Completed}
                else if locked.started_at.is_none(){
                    if locked.state==RunState::Evacuating{RunState::Evacuated}else{RunState::Expired}
                }else if list.iter().any(|member|member.state==MemberState::Lost){RunState::Lost}
                else{RunState::Evacuated};
            if !runs::finish(tx,run_id,locked.generation,locked.revision,terminal,infinity_core::time::filetime_now()).await.map_err(db_err)? {
                return Err(super::refusal(super::INVALID));
            }
        }
        Ok(Some(locked))
    }),|run,()|async move{Ok(run)}).await? else{return Ok(())};
    let room_rows=rooms::list(db,run_id).await.map_err(db_err)?;
    let mut live_systems:Vec<_>=room_rows.iter().map(|room|room.system_id).collect();
    live_systems.sort_unstable();
    let mut cleanup_gates=Vec::new();
    let running=world.running_handles();
    for system in live_systems {
        if running.iter().any(|(id,_)|*id==system) {cleanup_gates.push(world.lock_condition_snapshot(system).await.map_err(db_err)?);}
    }
    for room in &room_rows {
        let generation=room.generation;
        world.with(room.system_id,move|s| {
            if s.abyssal.as_ref().is_none_or(|state|state.run_id!=run_id||state.generation!=generation){return}
            let Some(mut state)=s.abyssal.take() else{return};
            state.closing=true;
            for resident in state.residents.values(){super::notifications::finished(s,resident.member.character_id,&state.content_id);}
            let ids:Vec<_>=s.balls().map(|ball|ball.id).collect();
            for id in ids {crate::space::abyssal::environment::remove_receiver(s,&mut state,id);s.reclaim_deployable(id);s.remove_ball(id);}
        }).await;
    }
    let entrance=objects::list(db,run_id).await.map_err(db_err)?.into_iter().find(|object|object.kind==infinity_storage::dao::abyssal::types::ObjectKind::Entrance);
    if let Some(entrance)=entrance {world.with(run.origin.system_id,move|s|{s.remove_ball(entrance.object_id);}).await;}
    // Exclusive leased systems cannot contain ordinary-space property. Surviving
    // member hulls have already returned; only unrecovered run-local items remain.
    let systems:Vec<_>=room_rows.iter().map(|room|room.system_id).collect();
    db.transaction(|tx,_:&mut()| {let systems=systems.clone();Box::pin(async move{
        for system in systems {
            for leftover in load_items(tx,ItemQuery::Location(system)).await.map_err(db_err)? {
                if let Some(state)=infinity_storage::dao::items::space_items::lock(tx,leftover.item_id).await.map_err(db_err)? {
                    infinity_storage::dao::jobs::cancel_deployable(tx,state.deployment_id).await.map_err(db_err)?;
                    if !infinity_storage::dao::items::space_items::delete_reclaimed(tx,state.item_id,state.deployment_id).await.map_err(db_err)? {
                        return Err(super::refusal(super::INVALID));
                    }
                }
                item::delete_lost(tx,leftover.item_id,&[]).await.map_err(db_err)?;
            }
        }
        leases::release(tx,run_id,run.generation).await.map_err(db_err)?;
        Ok::<(),CallError>(())
    })},|(),()|async{Ok(())}).await?;
    Ok(())
}

pub(crate) async fn expire_entrance(db:&Db,world:&Arc<World>,run:i64,generation:i64,system:i64,entrance:i64)->Result<(),CallError> {
    db.transaction(|tx,_:&mut()|Box::pin(async move{
        runs::expire_entrance(tx,run,generation,infinity_core::time::filetime_now()).await.map_err(db_err)?;Ok::<(),CallError>(())
    }),|(),()|async{Ok(())}).await?;
    world.with(system,move|s|{s.remove_ball(entrance);}).await;
    finish_if_terminal(db,world,run).await
}
