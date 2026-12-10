//! Post-commit upgrade/resource notices addressed to currently authorized pilots.
//! Gateway adapters alone encode public protobuf messages. No SolarSystem target
//! leaks private configuration or fuel access; recipients use live permissions.
use infinity_storage::{Executor,dao::{alliances,sovereignty::structures::HubRow}};
use infinity_service::call::{CallError,db_err};
use infinity_wire::protocol::target_group::Target;
use crate::db::outbox::Outbox;
use super::simulation::State;
pub(crate) async fn changed<X:Send>(ex:&(impl Executor+?Sized),outbox:&mut Outbox<X>,hub:&HubRow,state:&State,configured:bool)->Result<(),CallError>{
    let view=super::queries::view(state);
    let resources=crate::services::skyhooks::production::current()?;
    let (_,local)=crate::services::skyhooks::queries::local_harvest(ex,hub.system.system_id,&resources).await?;
    for character in alliances::pilots(ex,None,Some(hub.owner_id)).await.map_err(db_err)? {
        if !infinity_service::corporation::has(ex,character,hub.owner_id,infinity_core::consts::ROLE_STATION_MANAGER).await? {continue;}
        let target=Target::Character(u32::try_from(character).map_err(db_err)?);
        let notice=if configured {crate::gateway::sov_upgrades::configured(target.clone(),&view,&state.definitions)}else{crate::gateway::sov_upgrades::simulated(target.clone(),&view,&state.definitions)}.map_err(db_err)?;
        outbox.notify_gateway(notice);
        use crate::gateway::sov_resources::{ResourceProjection,resources_simulated};
        outbox.notify_gateway(resources_simulated(target,hub.structure.item_id,hub.system.system_id,
            ResourceProjection{local_harvest:state.row.power,available:state.row.power,allocated:state.row.power_allocated},
            ResourceProjection{local_harvest:local,available:state.row.workforce,allocated:state.row.workforce_allocated}).map_err(db_err)?);
    }
    Ok(())
}
