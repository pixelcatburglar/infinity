//! Corporation and alliance authority for mutual wars, as used by
//! `eve/client/script/ui/services/wars/mutualWarInvites.py`.
//! Reads `game.characters`, `game.corporations` and `game.alliances` membership and roles.
//! NPC corporations, aggressive wars, allies and paid treaties are unsupported.
use infinity_core::{consts::ROLE_DIRECTOR, messages};
use infinity_storage::{dao::{alliances, characters::crimewatch}, Executor}; use infinity_service::call::CallError;

fn refused() -> CallError { infinity_service::call::notify_error(messages::wars::AUTHORITY) }

pub(crate) async fn owner(ex: &(impl Executor + ?Sized), actor: i64) -> Result<i64, CallError> {
    let corp = crimewatch::corporation(ex, actor).await?.ok_or_else(refused)?;
    if !infinity_service::corporation::is_player_corp(corp) { return Err(refused()); }
    let alliance = alliances::live_corporation_alliance(ex, corp).await?.ok_or_else(refused)?;
    if let Some(alliance) = alliance {
        if !alliances::exists(ex, alliance).await? { return Err(refused()); }
        Ok(alliance)
    } else { Ok(corp) }
}
/// Lock the actor's current organization before war-owner business locks.
pub(super) async fn lock_actor(ex: &(impl Executor + ?Sized), actor: i64) -> Result<(), CallError> {
    let corp = crimewatch::corporation(ex, actor).await?.ok_or_else(refused)?;
    if !infinity_service::corporation::is_player_corp(corp) { return Err(refused()); }
    let alliance = alliances::live_corporation_alliance(ex, corp).await?.ok_or_else(refused)?;
    let alliances: Vec<i64> = alliance.into_iter().collect();
    if !infinity_storage::dao::corporations::registry::lock_admission(ex, &alliances, &[corp], &[actor]).await? { return Err(refused()); }
    Ok(())
}


pub(crate) async fn require_owner(ex: &(impl Executor + ?Sized), actor: i64, owner: i64) -> Result<(), CallError> {
    let corp = crimewatch::corporation(ex, actor).await?.ok_or_else(refused)?;
    if corp == owner && infinity_service::corporation::is_player_corp(corp)
        && alliances::live_corporation_alliance(ex, corp).await?.is_some()
        && infinity_service::corporation::has(ex, actor, corp, ROLE_DIRECTOR).await? { return Ok(()); }
    if alliances::exists(ex, owner).await? && infinity_social::alliances::executor_director(ex, actor, owner).await? { return Ok(()); }
    Err(refused())
}

pub(super) async fn valid_target(ex: &(impl Executor + ?Sized), owner: i64) -> Result<bool, CallError> {
    if alliances::exists(ex, owner).await? { return Ok(true); }
    Ok(infinity_service::corporation::is_player_corp(owner) && matches!(alliances::live_corporation_alliance(ex, owner).await?, Some(None)))
}
