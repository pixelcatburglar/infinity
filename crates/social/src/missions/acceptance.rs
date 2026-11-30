//! Mission acceptance and courier cargo in one managed transaction.
//! Mirrors agentMgr.DoAction; game.agent_missions, arc state and inventory commit together.
use super::{Agent, Mission, Kind, STATE_OFFERED, STATE_ACCEPTED, inventory::MissionInventory, mechanics::MissionEvents};
use infinity_storage::transaction::TransactionContext;
use infinity_service::call::{db_err, notify_error, CallError};
use infinity_core::{time::filetime_now, messages};
use infinity_sde::Sde;
use marshal::Value;
use std::{future::Future, sync::Arc};

pub async fn accept<O, D, DFut>(db: &impl TransactionContext<O>, sde: &Arc<Sde>, me: i64, agent: &Agent, mission: &Mission, dispatch: D) -> Result<(), CallError>
where O: Default + MissionInventory + MissionEvents,
    D: FnOnce((), O) -> DFut + Send, DFut: Future<Output = Result<(), CallError>> + Send {
    let (agent_id, station, mission_id, arc) = (agent.id, agent.station_id, mission.mission_id, mission.arc_id);
    let cargo = if mission.kind == Kind::Courier { mission.cargo } else { None };
    let stamp = filetime_now();
    let _lock = infinity_economy::market::lock().await;
    db.transaction(move |tx, outbox: &mut O| {
        let sde = sde.clone();
        Box::pin(async move {
            if infinity_storage::dao::missions::accept_offered(tx, me, agent_id, mission_id, STATE_OFFERED, STATE_ACCEPTED, stamp).await.map_err(db_err)? == 0 {
                return Err(notify_error(messages::MISSION_DELIVER_TO_STATION_HANGAR));
            }
            if let Some(arc) = arc {
                infinity_storage::dao::missions::set_arc_state(tx, me, arc, mission_id, "accepted", Some(stamp)).await.map_err(db_err)?;
            }
            if let Some((type_id, qty)) = cargo {
                outbox.deposit(tx, &sde, me, station, type_id, i64::from(qty)).await?;
            }
            outbox.mission_accepted(me, agent_id, mission_id);
            outbox.notify_client("OnAgentMissionChange", vec![Value::str("accepted"), Value::Int(agent_id)]);
            Ok(())
        })
    }, dispatch).await
}
