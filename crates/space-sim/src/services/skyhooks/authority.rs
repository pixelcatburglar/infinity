//! Live corporation management and extraction access for orbital skyhooks.
//! Reuses effective corporation roles and the shared access-group precedence.
//! Session corporation IDs never grant management or cargo access by themselves.
use infinity_storage::{Executor,dao::skyhooks::SkyhookRow};
use infinity_service::{call::{CallError,notify_error},corporation};
use infinity_core::{consts::ROLE_STATION_MANAGER,messages};
pub(crate) fn refused()->CallError { notify_error(messages::INSUFFICIENT_ROLE_FOR_OPERATION) }
pub(crate) fn not_found()->CallError {notify_error(messages::skyhooks::NOT_FOUND)}
pub(crate) async fn manage(ex:&(impl Executor+?Sized),character:i64,corporation:i64)->Result<(),CallError> {
    if !corporation::has(ex,character,corporation,ROLE_STATION_MANAGER).await? { return Err(refused()); }
    Ok(())
}
pub(crate) async fn authorised(ex:&(impl Executor+?Sized),character:i64,row:&SkyhookRow)->Result<bool,CallError> {
    let Some(group)=row.take_acl else { return Ok(false); };
    let member=infinity_social::access_groups::authority::membership(ex,character,group).await?;
    Ok((infinity_social::access_groups::MEMBER..=infinity_social::access_groups::ADMIN).contains(&member))
}
pub(crate) async fn acl(ex:&(impl Executor+?Sized),character:i64,group:Option<i64>)->Result<(),CallError> {
    if let Some(group)=group {
        let member=infinity_social::access_groups::authority::membership(ex,character,group).await?;
        if member!=infinity_social::access_groups::ADMIN { return Err(refused()); }
    }
    Ok(())
}
pub(crate) async fn gm(ex:&(impl Executor+?Sized),character:i64)->Result<(),CallError> {
    let user=infinity_storage::dao::characters::persistence::user_for_character(ex,character).await.map_err(infinity_service::call::db_err)?.ok_or_else(refused)?;
    let role=infinity_storage::dao::accounts::authentication::role(ex,user).await.map_err(infinity_service::call::db_err)?.unwrap_or(0);
    if role & infinity_core::consts::GM_ROLES==0 {return Err(refused());}
    Ok(())
}
