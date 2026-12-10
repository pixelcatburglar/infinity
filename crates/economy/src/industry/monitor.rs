//! Authorized station-industry material and job read projections.
//! Mirrors industryMonitor and industryManager with game jobs/items and immutable facility data.
//! Material availability shares installation's personal-only, preference-gated binding filter.
use super::*;
use crate::contracts::field;
use infinity_service::{call::CallResult, items::cap_client_quantity};
use infinity_sde::Sde;

pub async fn connect_job(db: &(impl Executor + ?Sized), sde: &Sde, me: i64, request: &Value) -> CallResult {
    let have = async {
        let bp = match request.get("blueprintID") {
            None | Some(Value::None) => None,
            Some(value) => {
                let id = value.as_int().filter(|id| *id > 0)
                    .ok_or_else(|| user_error(messages::MSG_BLUEPRINT_NOT_FOUND, vec![]))?;
                Some(industry_dao::blueprint(db, id).await.map_err(db_err)?
                    .ok_or_else(|| user_error(messages::MSG_BLUEPRINT_NOT_FOUND, vec![]))?)
            }
        };
        let fac = facility(sde, request.get("facilityID").and_then(Value::as_int).unwrap_or(0))?;
        let owner = if let Some(bp) = &bp {
            bp.owner
        } else {
            match request.get("inputLocation").and_then(|location| field(location, "ownerID")) {
                None | Some(Value::None) => me,
                Some(value) => value.as_int().filter(|id| *id > 0)
                    .ok_or_else(|| user_error(messages::MSG_INDUSTRY_BLUEPRINT_ACCESS_DENIED, vec![]))?,
            }
        };
        let locations = authorization::locations(db, sde, me, owner, &fac).await?;
        if let Some(bp) = &bp {
            if !locations.iter().any(|l| l.item_id == bp.location && l.flag_id == bp.flag && l.can_view) {
                return Err(user_error(messages::MSG_INDUSTRY_BLUEPRINT_ACCESS_DENIED, vec![]));
            }
        }
        let input = authorization::select_location(request.get("inputLocation"), &locations, true)?;
        let allowed_binding_owner = if owner == me && infinity_storage::dao::characters::soul_bound::industry_filter(db, me).await.map_err(db_err)? { Some(me) } else { None };
        industry_dao::available(db, owner, input.item_id, input.flag_id, allowed_binding_owner).await.map_err(db_err)
    }.await?;
    Ok(Value::tuple([Value::Int(1), Value::Dict(have.into_iter().map(|(t, q)| (Value::Int(i64::from(t)), Value::Int(cap_client_quantity(q)))).collect())]))
}
pub async fn jobs_by_owner(db: &(impl Executor + ?Sized), me: i64, owner: i64, completed: bool) -> CallResult {
    let cutoff = if completed { infinity_core::time::filetime_now().saturating_sub(infinity_config::game().industry.history_days.saturating_mul(infinity_core::consts::FILETIME_DAY)) } else { 0 };
    authorization::owner(db, me, owner, None).await?;
    industry_dao::jobs_by_owner(db, owner, completed, INDUSTRY_JOB_STATUS_INSTALLED, cutoff).await.map(|rows| Value::list(rows.iter().map(job_keyval))).map_err(db_err)
}
