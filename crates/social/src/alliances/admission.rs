//! Atomic authority checks and application decisions for both alliance registry clients.
//! Uses locked game membership, applications and history; live law marking is supplied at the original write boundary.
use super::*;
use infinity_storage::dao::corporations::registry;
use infinity_service::corporation::{self as permissions, is_player_corp};
use infinity_service::identity::Identity;
#[derive(Clone)]
pub enum Decision {
    Manager { text: String, state: i32 },
    Force { role: i64 },
    Join,
}

fn refused() -> CallError { notify_error(messages::INSUFFICIENT_ROLE_FOR_OPERATION) }

pub async fn actor_corp(ex: &(impl Executor + ?Sized), identity: &Identity) -> Result<i64, CallError> {
    let corp = registry::character_corp(ex, identity.char_id).await.map_err(db_err)?.ok_or_else(refused)?;
    if corp != identity.corp_id { return Err(refused()); }
    Ok(corp)
}

pub async fn director(ex: &(impl Executor + ?Sized), identity: &Identity, alliance: i64) -> Result<(), CallError> {
    let corp = actor_corp(ex, identity).await?;
    let (_, roles) = membership(ex, identity.char_id).await?;
    if roles & ROLE_DIRECTOR == 0 || dao::live_corporation_alliance(ex, corp).await.map_err(db_err)? != Some(Some(alliance))
        || dao::executor_corp(ex, alliance).await.map_err(db_err)? != Some(corp)
        || !dao::exists(ex, alliance).await.map_err(db_err)? { return Err(refused()); }
    Ok(())
}

pub async fn ceo(ex: &(impl Executor + ?Sized), identity: &Identity, corp: i64) -> Result<(), CallError> {
    if actor_corp(ex, identity).await? != corp || !is_player_corp(corp) || !permissions::is_active_ceo(ex, identity.char_id, corp).await? {
        return Err(notify_error(messages::PLAYER_CORP_CEO_REQUIRED));
    }
    Ok(())
}


pub async fn applications(ex: &(impl Executor + ?Sized), identity: &Identity, alliance: i64, corp: i64) -> CallResult {
            if !registry::lock_admission(ex, &[alliance], &[corp], &[identity.char_id]).await.map_err(db_err)? { return Err(refused()); }
            director(ex, &identity, alliance).await?;
            let rows = dao::applications(ex, dao::ApplicationFilter::Alliance(alliance)).await.map_err(db_err)?;
            let header = application_header();
            let rows = rows.into_iter().map(|r| (r.corporation, header.row(&application_line(r)))).collect();
            Ok(indexed_rowset(&header, "corporationID", rows))
}

pub async fn decide<O: AllianceEffects>(ex: &(impl Executor + ?Sized), outbox: &mut O, identity: &Identity, actor: i64, alliance: i64, corp: i64, alliances: &[i64], decision: &Decision, now: i64, admitted: &O::Admitted, mark_written: impl FnOnce() + Send) -> Result<(), CallError> {
            if !registry::lock_admission(ex, alliances, &[actor, corp], &[identity.char_id]).await.map_err(db_err)? { return Err(refused()); }
            dao::lock_applications(ex, corp).await.map_err(db_err)?;
            let current = dao::applications(ex, dao::ApplicationFilter::Corporation(corp)).await.map_err(db_err)?;
            if current.iter().any(|a| alliances.binary_search(&a.alliance).is_err()) { return Err(refused()); }
            match &decision {
                Decision::Manager { .. } => director(ex, &identity, alliance).await?,
                Decision::Force { role } => { actor_corp(ex, &identity).await?; if role & infinity_core::consts::GM_ROLES == 0 { return Err(refused()); } },
                Decision::Join => ceo(ex, &identity, corp).await?,
            }
            if !dao::exists(ex, alliance).await.map_err(db_err)? { return Err(notify_error(messages::ALLIANCE_NOT_FOUND)); }
            let allied = dao::live_corporation_alliance(ex, corp).await.map_err(db_err)?.ok_or_else(|| notify_error(messages::CORP_NOT_FOUND))?;
            let application = match &decision {
                Decision::Join => None,
                _ => Some(dao::application(ex, alliance, corp).await.map_err(db_err)?.filter(|a| a.state == APP_NEW).ok_or_else(|| notify_error(messages::ALLIANCE_APPLICATION_NOT_FOUND))?),
            };
            let rejecting = matches!(&decision, Decision::Manager { state, .. } if *state == APP_REJECTED);
            if !rejecting && allied.is_some() { return Err(notify_error(messages::TARGET_CORP_ALREADY_IN_ALLIANCE)); }
            if let Decision::Manager { state, .. } = &decision {
                if *state != APP_ACCEPTED && *state != APP_REJECTED { return Err(notify_error(messages::ALLIANCE_APPLICATION_STATUS_INVALID)); }
            }
            let old_alliance = if rejecting { None } else { alliance_line_of(ex, alliance).await? };
            mark_written();
            if !rejecting { set_alliance(ex, outbox, corp, Some(alliance), now, admitted).await?; }
            if let Some(application) = application {
                let text = match &decision { Decision::Manager { text, .. } => text.as_str(), _ => application.text.as_str() };
                let state = if rejecting { APP_REJECTED } else { APP_EFFECTIVE };
                if dao::update_application(ex, alliance, corp, text, state, APP_NEW).await.map_err(db_err)? != 1 { return Err(notify_error(messages::ALLIANCE_APPLICATION_NOT_FOUND)); }
                queue_application_changed(ex, outbox, alliance, corp, Some(application_line(application))).await?;
            }
            if !rejecting {
                for app in dao::delete_other_applications(ex, corp, alliance, APP_NEW).await.map_err(db_err)? {
                    queue_application_changed(ex, outbox, app.alliance, corp, Some(application_line(app))).await?;
                }
                queue_member_changed(ex, outbox, alliance, corp, None).await?;
                queue_alliance_changed(ex, outbox, alliance, old_alliance).await?;
            }
            Ok(())
}
