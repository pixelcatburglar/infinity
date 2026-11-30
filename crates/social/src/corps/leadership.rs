//! CEO resignation planning and admission-locked succession/dissolution writes.
//! Reads current membership, docked presence, effective skills, shares and open market
//! orders; law fencing and publication remain in the real server adapter.
use super::*;
use super::registry_members as members;
use super::roles::potential_ceos;

pub enum Resignation {
    Handover { corporation: i64, next: i64 },
    Choices(Vec<i64>),
    Dissolve { corporation: i64, others: Vec<i64> },
}

pub async fn prepare(db: &(impl Executor + ?Sized), sde: &Sde, me: i64, bound: i64, successor: Option<i64>) -> Result<Resignation, CallError> {
    let (corp, _) = membership(db, me).await?;
    if corp != bound || !is_player_corp(corp) || !permissions::is_active_ceo(db, me, corp).await? {
        return Err(CallError::User { msg: messages::MSG_ONLY_CEO_CAN_RESIGN.into(), dict: vec![] });
    }
    if members(db, corp, registry::MemberFilter::Include, &[me]).await?.first().and_then(|row| row.station_id).is_none() {
        return Err(notify_error(messages::corporations::CEO_RESIGN_DOCK));
    }
    match successor {
        Some(next) => {
            if !potential_ceos(db, sde, corp, me).await?.contains(&next) {
                return Err(notify_error(messages::MEMBER_CANNOT_BECOME_CEO));
            }
            Ok(Resignation::Handover { corporation: corp, next })
        }
        None => {
            let others = members(db, corp, registry::MemberFilter::Exclude, &[me]).await?.into_iter().map(|row| row.character_id).collect();
            let candidates = potential_ceos(db, sde, corp, me).await?;
            Ok(if candidates.is_empty() { Resignation::Dissolve { corporation: corp, others } } else { Resignation::Choices(candidates) })
        }
    }
}

pub async fn handover_in(tx: &(impl Executor + ?Sized), sde: &Sde, outbox: &mut impl runtime::GovernanceEffects, corp: i64, me: i64, next: i64, now: i64) -> Result<(), CallError> {
    if !registry::lock_admission(tx, &[], &[corp], &[me, next]).await.map_err(db_err)?
        || !permissions::is_active_ceo(tx, me, corp).await?
        || !potential_ceos(tx, sde, corp, me).await?.contains(&next) { return Err(notify_error(messages::MEMBER_CANNOT_BECOME_CEO)); }
    if members(tx, corp, registry::MemberFilter::Include, &[me]).await?.first().and_then(|row| row.station_id).is_none() {
        return Err(notify_error(messages::corporations::CEO_RESIGN_DOCK));
    }
    ceo::handover_in(tx, sde, outbox, corp, me, next, me, now).await
}

pub async fn dissolve_in(tx: &(impl Executor + ?Sized), sde: &Sde, outbox: &mut impl runtime::GovernanceEffects, corp: i64, me: i64, others: Vec<i64>, now: i64, mark_written: impl FnOnce() + Send) -> Result<Vec<(i64, i64)>, CallError> {
    let mut locked = others.clone();
    locked.push(me);
    if !registry::lock_admission(tx, &[], &[corp], &locked).await.map_err(db_err)?
        || !permissions::is_active_ceo(tx, me, corp).await?
        || !potential_ceos(tx, sde, corp, me).await?.is_empty() { return Err(notify_error(messages::MEMBER_CANNOT_BECOME_CEO)); }
    let current: Vec<i64> = members(tx, corp, registry::MemberFilter::Exclude, &[me]).await?.into_iter().map(|row| row.character_id).collect();
    if current != others { return Err(notify_error(messages::MEMBER_CANNOT_BECOME_CEO)); }
    if members(tx, corp, registry::MemberFilter::Include, &[me]).await?.first().and_then(|row| row.station_id).is_none() {
        return Err(notify_error(messages::corporations::CEO_RESIGN_DOCK));
    }
    if registry::headquarters(tx, corp).await.map_err(db_err)?.is_some_and(|row| row.alliance_id.is_some()) {
        return Err(notify_error(messages::corporations::DISSOLVE_ALLIANCE));
    }
    if infinity_storage::dao::market::orders::has_open_owner_orders(tx, corp).await.map_err(db_err)? {
        return Err(notify_error(messages::market::CORPORATION_OPEN_ORDERS));
    }
    let audience = infinity_storage::dao::characters::members::active_ids(tx, corp).await.map_err(db_err)?;
    mark_written();
    registry::close_corp(tx, corp).await.map_err(db_err)?;
    notifications::liquidation(tx, outbox, &audience, corp).await?;
    audit::event(tx, me, me, corp, audit::CEASED_CEO, now).await?;
    audit::event(tx, me, me, corp, audit::DISSOLVED, now).await?;
    let mut moved = Vec::with_capacity(others.len() + 1);
    for other in others {
        let school = school_corp(tx, sde, other).await?;
        set_corp(tx, sde, outbox, other, me, school, [0; 4], now).await?;
        moved.push((other, school));
    }
    moved.push((me, leave_inner(tx, sde, outbox, me, me, now).await?));
    Ok(moved)
}
