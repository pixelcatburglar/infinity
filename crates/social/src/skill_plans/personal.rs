//! Personal plan operations for the public skill-plan client.
//! Uses game plan and tracking tables and the startup SDE; every entry accepts
//! only personally owned definitions and corporation identifiers stay absent.
use infinity_core::consts::UUID_LEN;
use infinity_storage::dao::skills::{plans::{self, Owner}, plan_tracking}; use infinity_service::identity::Identity;
use infinity_sde::Sde;
use std::sync::Arc;
use super::{Error, validation, runtime::PlanDatabase};

pub async fn create<C: PlanDatabase>(identity: &Identity, db: &C, sde: &Sde, id: &[u8], name: &str, description: &str, skills: &[i32], levels: &[i32]) -> Result<(), Error> {
    if !super::valid_id(id) { return Err(Error::Invalid); }
    if validation::text_units(name) > validation::MAX_NAME || validation::text_units(description) > validation::MAX_DESCRIPTION || !validation::sequence(sde, skills, levels) { return Err(Error::Precondition); }
    let char_id = identity.char_id;
    let id: [u8; UUID_LEN] = id.try_into().map_err(|_| Error::Invalid)?;
    let payload = Arc::new((name.to_owned(), description.to_owned(), skills.to_vec(), levels.to_vec()));
    db.transaction(|tx, _: &mut C::Outbox| {
        let payload = Arc::clone(&payload);
        Box::pin(async move {
            infinity_storage::dao::characters::selection::lock_character(tx, char_id).await?;
            if plans::all(tx, Owner::Character(char_id)).await?.len() >= validation::MAX_PLANS { return Err(Error::Precondition); }
            plans::create(tx, &id, Owner::Character(char_id), &payload.0, &payload.1, &payload.2, &payload.3, None).await?;
            Ok(())
        })
    }, |v, _| std::future::ready(Ok(v))).await
}
pub async fn all(identity: &Identity, db: &(impl infinity_storage::Executor + ?Sized)) -> Result<Vec<Vec<u8>>, Error> { Ok(plans::all(db, Owner::Character(identity.char_id)).await?) }
pub async fn get(identity: &Identity, db: &(impl infinity_storage::Executor + ?Sized), id: &[u8], shared: bool) -> Result<Option<plans::Plan>, Error> {
    if !super::valid_id(id) { return Err(Error::Invalid); }
    // A shared read returns any personally owned definition; corporation rows are absent.
    let row = plans::get(db, id, if shared { None } else { Some(Owner::Character(identity.char_id)) }).await?
        .filter(|plan| matches!(plan.owner, Owner::Character(_)));
    if row.is_none() && !shared { return Err(Error::Missing); }
    Ok(row)
}
pub async fn active(identity: &Identity, db: &(impl infinity_storage::Executor + ?Sized)) -> Result<(Option<plan_tracking::Tracking>, Option<plans::Plan>), Error> {
    let tracking = plan_tracking::get(db, identity.char_id).await?;
    let row = if let Some(id) = tracking.as_ref().and_then(|t| t.personal_plan_id.as_ref()) { plans::get(db, id, Some(Owner::Character(identity.char_id))).await? } else { None };
    Ok((tracking, row))
}
pub async fn set_active<C: PlanDatabase>(identity: &Identity, db: &C, sde: &Sde, id: &[u8]) -> Result<(), Error> {
    if id.len() != UUID_LEN { return Err(Error::Invalid); }
    let prefix = UUID_LEN - std::mem::size_of::<u32>();
    let certified = if id[..prefix].iter().all(|b| *b == 0) { let n = u32::from_be_bytes(id[prefix..].try_into().map_err(|_| Error::Invalid)?); (n != 0 && sde.skill_plans.contains(n)).then_some(i64::from(n)) } else { None };
    let char_id = identity.char_id;
    let id: [u8; UUID_LEN] = id.try_into().map_err(|_| Error::Invalid)?;
    db.transaction(|tx, _: &mut C::Outbox| Box::pin(async move {
        infinity_storage::dao::characters::selection::lock_character(tx, char_id).await?;
        if id.iter().all(|b| *b == 0) { plan_tracking::clear(tx, char_id).await?; }
        else if let Some(certified) = certified { plan_tracking::set(tx, char_id, None, Some(certified)).await?; }
        else {
            plans::lock(tx, &id).await?;
            if plans::get(tx, &id, Some(Owner::Character(char_id))).await?.is_none() { return Err(Error::Missing); }
            plan_tracking::set(tx, char_id, Some(&id), None).await?;
        }
        Ok(())
    }), |v, _| std::future::ready(Ok(v))).await
}
pub async fn delete<C: PlanDatabase>(identity: &Identity, db: &C, id: &[u8]) -> Result<(), Error> {
    if !super::valid_id(id) { return Err(Error::Invalid); }
    let id: [u8; UUID_LEN] = id.try_into().map_err(|_| Error::Invalid)?;
    super::change_personal(db, identity.char_id, id, super::PlanMutation::Delete).await
}
pub async fn set_field<C: PlanDatabase>(identity: &Identity, db: &C, id: &[u8], field: plans::Field, value: &str) -> Result<(), Error> {
    let limit = match field { plans::Field::Name => validation::MAX_NAME, plans::Field::Description => validation::MAX_DESCRIPTION };
    if validation::text_units(value) > limit { return Err(Error::Precondition); }
    if !super::valid_id(id) { return Err(Error::Invalid); }
    let id: [u8; UUID_LEN] = id.try_into().map_err(|_| Error::Invalid)?;
    let value: Arc<str> = Arc::from(value);
    super::change_personal(db, identity.char_id, id, super::PlanMutation::Field { field, value }).await
}
pub async fn set_requirements<C: PlanDatabase>(identity: &Identity, db: &C, sde: &Sde, id: &[u8], skills: &[i32], levels: &[i32]) -> Result<(), Error> {
    if !super::valid_id(id) { return Err(Error::Invalid); }
    if !validation::sequence(sde, skills, levels) { return Err(Error::Precondition); }
    let id: [u8; UUID_LEN] = id.try_into().map_err(|_| Error::Invalid)?;
    let requirements = Arc::new((skills.to_vec(), levels.to_vec()));
    super::change_personal(db, identity.char_id, id, super::PlanMutation::Requirements(requirements)).await
}
