//! Upgrade queries share deadline reconciliation with scheduler and actor load.
//! Recon exposes priority/type/state only and checks the current ownership epoch;
//! it deliberately bypasses management and fuel ACL, never returning private data.
use infinity_storage::{Executor,dao::sov_upgrades as dao};
use infinity_service::{identity::Identity,call::{CallError,db_err}};
use super::{model::{Resources,HubUpgrades,InstalledUpgrade},authority,simulation::State};
pub(crate) fn view(state:&State)->HubUpgrades {
    HubUpgrades{hub:state.row.hub,last_updated:state.row.settled_at,definition_version:state.row.definition_version.clone(),upgrades:state.upgrades.iter().map(|u|InstalledUpgrade{type_id:u.type_id,configured_online:u.configured_online,power_state:u.power_state}).collect()}
}
pub(crate) async fn get_hub_upgrades(resources:Resources,identity:Identity,hub:i64)->Result<HubUpgrades,CallError> {
    super::recovery::advance(&resources,hub).await?;
    let current=authority::hub(&resources.db,hub).await?;authority::access(&resources.db,identity,&current,true).await?;
    Ok(match State::load(&resources.db,hub).await? {Some(state)=>view(&state),None=>HubUpgrades{hub,last_updated:infinity_core::time::filetime_now(),definition_version:crate::lua::current_sov_upgrades()?.version.clone(),upgrades:Vec::new()}})
}
/// Minimal installed-state view for a successfully completed reconnaissance.
pub struct ReconUpgrade {pub type_id:i32,pub power_state:i32}
/// Read priority order and verify the exact current physical Hub/claim epoch in
/// one database snapshot. No fuel or access-group data is selected.
pub async fn read_installed_for_recon(ex:&(impl Executor+?Sized),hub:i64,expected_epoch:i64)->Result<Vec<ReconUpgrade>,CallError> {
    Ok(dao::recon(ex,hub,expected_epoch).await.map_err(db_err)?.ok_or_else(authority::not_found)?.into_iter().map(|u|ReconUpgrade{type_id:u.type_id,power_state:u.power_state}).collect())
}
