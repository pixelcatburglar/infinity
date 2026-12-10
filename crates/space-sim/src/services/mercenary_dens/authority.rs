//! Effective expert-aware skills and actual account clone-grade den limits.
//! Mirrors mercenaryden GetMaximum; no session flags grant deployment eligibility.
use infinity_storage::Executor;
use infinity_service::call::{CallError,db_err,notify_error};
pub(crate) fn refused()->CallError {notify_error(infinity_core::messages::mercenary_dens::REFUSED)}
pub(crate) fn not_found()->CallError {notify_error(infinity_core::messages::mercenary_dens::NOT_FOUND)}
pub(crate) async fn maximum(ex:&(impl Executor+?Sized),sde:&infinity_sde::Sde,character:i64,at:i64)->Result<(i64,i64),CallError> {
    let policy=super::production::current()?;
    let user=infinity_storage::dao::characters::persistence::user_for_character(ex,character).await.map_err(db_err)?.ok_or_else(refused)?;
    let grade=infinity_service::subscriptions::current(ex,user,at).await?;
    let skills=infinity_service::skills::snapshot_at(ex,sde,character,at).await?;
    let maximum=if grade==infinity_service::subscriptions::OMEGA {i64::from(skills.level(policy.skill_type))*policy.dens_per_skill_level} else {0};
    Ok((maximum.min(policy.absolute_maximum),policy.absolute_maximum))
}
pub(crate) async fn gm(ex:&(impl Executor+?Sized),character:i64)->Result<(),CallError> {
    let user=infinity_storage::dao::characters::persistence::user_for_character(ex,character).await.map_err(db_err)?.ok_or_else(refused)?;
    let role=infinity_storage::dao::accounts::authentication::role(ex,user).await.map_err(db_err)?.unwrap_or(0);
    if role & infinity_core::consts::ROLE_GML==0 {return Err(refused());} Ok(())
}
