//! Live Hub ownership, management and private fuel ACL authorization.
//! Reuses effective corporation roles and shared ACL precedence. A session or
//! client-supplied corporation never grants access by itself.
use infinity_storage::{Executor,dao::{sovereignty::structures::{self,HubRow},alliances}};
use infinity_service::{identity::Identity,corporation,call::{CallError,db_err,notify_error}};
pub(crate) fn refused()->CallError {notify_error(infinity_core::messages::INSUFFICIENT_ROLE_FOR_OPERATION)}
pub(crate) fn not_found()->CallError {notify_error(infinity_core::messages::sov_upgrades::NOT_FOUND)}
pub(crate) fn bad_request()->CallError {notify_error(infinity_core::messages::sov_upgrades::BAD_REQUEST)}
pub(crate) fn conflict()->CallError {notify_error(infinity_core::messages::sov_upgrades::CONFLICT)}
pub(crate) async fn hub(ex:&(impl Executor+?Sized),item:i64)->Result<HubRow,CallError> {
    let row=structures::read(ex,item).await.map_err(db_err)?.ok_or_else(not_found)?;
    structures::snapshots(ex,Some(row.system_id),None).await.map_err(db_err)?.into_iter().find(|h|h.structure.item_id==item).ok_or_else(not_found)
}
pub(crate) async fn access(ex:&(impl Executor+?Sized),identity:Identity,hub:&HubRow,manage:bool)->Result<(),CallError> {
    let authority=corporation::load(ex,identity.char_id).await?.ok_or_else(refused)?;
    let alliance=alliances::live_corporation_alliance(ex,authority.corporation).await.map_err(db_err)?.flatten();
    if !authority.live || hub.system.alliance_id.is_none() || alliance!=hub.system.alliance_id || hub.system.claim_corporation_id!=Some(hub.owner_id)
        || !corporation::allows(&authority,hub.owner_id,infinity_core::consts::ROLE_STATION_MANAGER) && manage {return Err(refused());}
    Ok(())
}
pub(crate) async fn fuel_access(ex:&(impl Executor+?Sized),identity:Identity,hub:&HubRow,acl:Option<i64>)->Result<(),CallError> {
    if hub.system.alliance_id.is_none() || hub.system.claim_corporation_id!=Some(hub.owner_id) {return Err(refused());}
    if corporation::has(ex,identity.char_id,hub.owner_id,infinity_core::consts::ROLE_STATION_MANAGER).await? {return Ok(());}
    if let Some(group)=acl {
        let membership=infinity_social::access_groups::authority::membership(ex,identity.char_id,group).await?;
        if (infinity_social::access_groups::MEMBER..=infinity_social::access_groups::ADMIN).contains(&membership) {return Ok(());}
    }
    Err(refused())
}
