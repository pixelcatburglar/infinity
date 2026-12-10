//! Exact project arithmetic, canonical identifiers and current corporation authority.
//! Public configuration mirrors goalMessenger; wallet values remain exact numeric(36,2).
//! No policy evaluation or database mutation occurs in these helpers.
use infinity_core::{consts::{FILETIME_SECOND,FILETIME_UNIX_EPOCH,ROLE_DIRECTOR,ROLE_PROJECT_MANAGER},isk::IskAmount};
use infinity_service::corporation;
use infinity_storage::Executor;
use crate::lua::content::corporation_projects::model::{Draft, Timestamp, Currency};
use super::Error;

/// Protobuf Currency's nanos per whole unit.
const NANOS_PER_UNIT:i128=1_000_000_000;
/// ISK's canonical two-decimal quantum, expressed in protobuf nanos.
const NANOS_PER_CENT:i128=NANOS_PER_UNIT/100;
/// Server bounded-query policy; the client's ordinary page size is 25.
pub(super) const MAX_PAGE:u32=100;

pub(crate) fn uuid(id:&str)->Result<[u8;16],Error>{ infinity_content::uuid_text::parse(id,infinity_content::uuid_text::Case::Lowercase).ok_or(Error::Invalid) }
pub(crate) fn id_text(id:&[u8;16])->String{infinity_content::uuid_text::format(id)}
pub(super) fn new_id()->Result<String,Error>{
    let mut id=[0;16];getrandom::fill(&mut id).map_err(|error|Error::Internal(infinity_service::call::CallError::Internal(anyhow::anyhow!("project identifier allocation failed: {error}"))))?;
    Ok(id_text(&id))
}
pub(crate) fn timestamp(at:i64)->Timestamp{let(seconds,nanos)=infinity_core::time::unix_parts_from_filetime(at);Timestamp{seconds,nanos}}
/// Ceil to the database's FILETIME quantum so an exact deadline never expires early.
pub(crate) fn filetime(at:Timestamp)->Result<i64,Error>{
    if !(0..NANOS_PER_UNIT as i32).contains(&at.nanos){return Err(Error::Invalid)}
    let ticks=i128::from(at.seconds).checked_mul(i128::from(FILETIME_SECOND)).and_then(|v|v.checked_add(i128::from(FILETIME_UNIX_EPOCH))).ok_or(Error::Invalid)?;
    let quantum=NANOS_PER_UNIT/i128::from(FILETIME_SECOND);
    i64::try_from(ticks+(i128::from(at.nanos)+quantum-1)/quantum).map_err(|_|Error::Invalid)
}
/// Resolve a positive protobuf interval through the same exact timestamp conversion.
pub(crate) fn interval_end(start:Timestamp,duration:crate::lua::content::corporation_projects::model::Duration)->Result<i64,Error>{
    if duration.seconds<0||!(0..NANOS_PER_UNIT as i32).contains(&duration.nanos){return Err(Error::Invalid)}
    let seconds=start.seconds.checked_add(duration.seconds).ok_or(Error::Invalid)?;
    let nanos=i64::from(start.nanos)+i64::from(duration.nanos);
    let end=filetime(Timestamp{seconds:seconds.checked_add(nanos/NANOS_PER_UNIT as i64).ok_or(Error::Invalid)?,nanos:(nanos%NANOS_PER_UNIT as i64) as i32})?;
    if end<=filetime(start)?{return Err(Error::Invalid)}Ok(end)
}
/// Compute floor(units * rate) only once, after exact nanos multiplication.
/// Quotient/remainder decomposition avoids a 192-bit intermediate without allocation.
pub(crate) fn floor_amount(rate_nanos:i128,units:u64)->Result<IskAmount,Error>{
    if rate_nanos<0{return Err(Error::Invalid)}
    let units=i128::from(units);
    let whole=(rate_nanos/NANOS_PER_CENT).checked_mul(units).ok_or(Error::Invalid)?;
    let fraction=(rate_nanos%NANOS_PER_CENT)*units/NANOS_PER_CENT;
    whole.checked_add(fraction).and_then(IskAmount::from_cents).ok_or(Error::Invalid)
}
pub(crate) fn currency(rate_nanos:i128)->Result<Currency,Error>{
    Ok(Currency{units:i64::try_from(rate_nanos/NANOS_PER_UNIT).map_err(|_|Error::Invalid)?,nanos:(rate_nanos%NANOS_PER_UNIT) as i32})
}
pub(crate) fn draft(row:&infinity_storage::dao::projects::ProjectRow)->Result<Draft,Error>{serde_json::from_str(&row.draft).map_err(|e|Error::from(anyhow::Error::from(e)))}
pub(crate) async fn authority(ex:&(impl Executor+?Sized),character:i64,corporation:i64)->Result<corporation::Authority,Error>{
    corporation::load(ex,character).await?.filter(|a|a.live&&a.corporation==corporation&&corporation::is_player_corp(corporation)).ok_or(Error::Forbidden)
}
pub(crate) async fn manager(ex:&(impl Executor+?Sized),character:i64,corporation:i64)->Result<corporation::Authority,Error>{
    let a=authority(ex,character,corporation).await?;
    if !corporation::allows(&a,corporation,ROLE_DIRECTOR|ROLE_PROJECT_MANAGER){return Err(Error::Forbidden)}
    Ok(a)
}
