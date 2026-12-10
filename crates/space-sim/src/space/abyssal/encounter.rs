//! One frozen Vila child wave on the controller's first admitted combat action.
//! Children use the ordinary NPC producer, never count toward the gate, and are
//! deactivated without kill, bounty or loot credit when their controller dies.
use crate::space::System;
use super::Room;

pub(crate) fn first_action(s:&mut System,room:&mut Room,controller:i64) {
    let Some(slot)=room.npc_ids.iter().position(|id|*id==controller) else{return};
    if !room.plan.npcs.iter().any(|npc|npc.controller_slot==Some(slot as i64)) || !room.activated_controllers.insert(controller) {return}
    let children:Vec<_>=room.plan.npcs.iter().enumerate().filter(|(_,npc)|npc.controller_slot==Some(slot as i64))
        .map(|(index,npc)|(room.npc_ids[index],npc.clone())).collect();
    let Some(world)=s.world.upgrade() else{return};
    let db=room.db.clone();let content=room.content.clone();let system=s.system_id();let run=room.run_id;let generation=room.generation;
    s.defer(async move {
        for (id,child) in children {
            let valid=world.with(system,move|s| s.abyssal.as_ref().is_some_and(|room|room.matches(run,generation)
                && room.objects.get(&controller).is_some_and(|object|object.accepted_death_at.is_none()))).await.unwrap_or(false);
            if !valid {break}
            if let Err(error)=crate::services::abyssal::encounter::spawn(&db,&world,system,id,child.type_id,child.position,&content).await {
                tracing::warn!(?error,id,"Abyss Vila child admission failed");break;
            }
            world.with(system,move|s| {
                let valid=s.abyssal.as_ref().is_some_and(|room|room.matches(run,generation)
                    && room.objects.get(&controller).is_some_and(|object|object.accepted_death_at.is_none()));
                if valid {super::receiver_enter(s,id)} else {s.remove_ball(id);}
            }).await;
        }
    });
}

pub(crate) fn controller_died(s:&mut System,room:&mut Room,controller:i64) {
    let Some(slot)=room.npc_ids.iter().position(|id|*id==controller) else{return};
    let children:Vec<_>=room.plan.npcs.iter().enumerate().filter(|(_,npc)|npc.controller_slot==Some(slot as i64))
        .map(|(index,_)|room.npc_ids[index]).collect();
    for child in children {
        super::environment::remove_receiver(s,room,child);
        s.remove_ball(child);
    }
}
