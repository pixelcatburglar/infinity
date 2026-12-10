//! Integer split production over retained resource-definition segments.
//! Mirrors get_reagent_split_production_data_at_time: whole cycles, fractional
//! split carry, and overflow filling secure before surplus. Uses skyhook rows
//! and Registry definitions; no timer, static SQL or floating point production.
use std::{collections::BTreeMap,sync::Arc};
use infinity_storage::{Executor,dao::skyhooks::{self,SkyhookRow,StockRow}};
use infinity_service::call::{CallError,db_err};
use infinity_sde::sov_resources::Reagent;
use crate::{db::outbox::Outbox,lua::{self,content::sov_infrastructure::{Definitions,NAMESPACE}}};
/// The resource protocol expresses the secured fraction in percent.
const PERCENT:i128=100;
fn invalid()->CallError { db_err(anyhow::anyhow!("invalid skyhook production segment")) }
pub(crate) fn advance(stock:&mut StockRow,definition:&Reagent,elapsed:i64)->Result<(),CallError> {
    let period=i128::from(definition.cycle_period)*i128::from(infinity_core::consts::FILETIME_SECOND);
    let time=i128::from(stock.phase)+i128::from(elapsed);
    if period<=0 || time<0 {return Err(invalid());}
    let cycles=time/period;
    stock.phase=i64::try_from(time%period).map_err(|_|invalid())?;
    let produced=cycles*i128::from(definition.amount_per_cycle);
    produce(stock,definition,produced)
}
fn add_fraction(left:i128,left_den:i128,right:i128,right_den:i128)->Result<(i128,i128),CallError> {
    let common=gcd(left_den,right_den);
    let numerator=left.checked_mul(right_den/common).and_then(|value|right.checked_mul(left_den/common).and_then(|other|value.checked_add(other))).ok_or_else(invalid)?;
    let denominator=left_den.checked_mul(right_den/common).ok_or_else(invalid)?;
    let divisor=gcd(numerator,denominator);
    Ok((numerator/divisor,denominator/divisor))
}
fn produce(stock:&mut StockRow,definition:&Reagent,produced:i128)->Result<(),CallError> {
    allocate(stock,definition,produced,produced*i128::from(definition.secured_percentage),PERCENT)
}
fn allocate(stock:&mut StockRow,definition:&Reagent,produced:i128,secure_earned:i128,secure_den:i128)->Result<(),CallError> {
    let (prior,prior_den)=add_fraction(i128::from(stock.secure_credit_num),i128::from(stock.secure_credit_den),i128::from(stock.split_phase),PERCENT)?;
    let (split,split_den)=add_fraction(prior,prior_den,secure_earned,secure_den)?;
    let secured=(split/split_den).min(produced);
    // Historical secure entitlement is independent of the rate of the units
    // paying it. Keep hundredths in split_phase and the exact residual below;
    // a whole entitlement may wait here when no whole total unit is payable.
    let remainder=split-secured*split_den;
    let phase=remainder.checked_mul(PERCENT).ok_or_else(invalid)?.checked_div(split_den).ok_or_else(invalid)?.min(PERCENT-1);
    let common=gcd(split_den,PERCENT);
    let numerator=remainder.checked_mul(PERCENT/common).and_then(|value|phase.checked_mul(split_den/common).and_then(|other|value.checked_sub(other))).ok_or_else(invalid)?;
    let denominator=split_den.checked_mul(PERCENT/common).ok_or_else(invalid)?;
    let divisor=gcd(numerator,denominator);
    stock.split_phase=i64::try_from(phase).map_err(|_|invalid())?;
    stock.secure_credit_num=i64::try_from(numerator/divisor).map_err(|_|invalid())?;
    stock.secure_credit_den=i64::try_from(denominator/divisor).map_err(|_|invalid())?;
    let unsecured=produced-secured;
    let secure_room=i128::from((definition.secured_capacity-stock.secure).max(0));
    let surplus_room=i128::from((definition.unsecured_capacity-stock.surplus).max(0));
    let to_secure=secured.min(secure_room);
    let to_surplus=unsecured.min(surplus_room);
    let overflow=produced-to_secure-to_surplus;
    let extra_secure=overflow.min(secure_room-to_secure);
    let extra_surplus=(overflow-extra_secure).min(surplus_room-to_surplus);
    stock.secure=i64::try_from(i128::from(stock.secure)+to_secure+extra_secure).map_err(|_|invalid())?;
    stock.surplus=i64::try_from(i128::from(stock.surplus)+to_surplus+extra_surplus).map_err(|_|invalid())?;
    if stock.secure>=definition.secured_capacity && stock.surplus>=definition.unsecured_capacity {
        stock.credit_num=0;stock.credit_den=1;
        stock.split_phase=0;stock.secure_credit_num=0;stock.secure_credit_den=1;
    }
    Ok(())
}
fn gcd(mut left:i128,mut right:i128)->i128 {
    while right!=0 {let remainder=left%right;left=right;right=remainder;}
    left
}
/// Convert only time earned before the boundary. The retained fraction never
/// accrues post-boundary time; its first whole units pay at a later cutover.
pub(crate) fn cutover(stock:&mut StockRow,old:&Reagent)->Result<(),CallError> {
    let period=i128::from(old.cycle_period)*i128::from(infinity_core::consts::FILETIME_SECOND);
    let denominator=i128::from(stock.credit_den);
    let common=gcd(period,denominator);
    let right=period/common;
    let full_den=denominator.checked_mul(right).ok_or_else(invalid)?;
    let accrued=i128::from(stock.phase).checked_mul(i128::from(old.amount_per_cycle)).and_then(|value|value.checked_mul(denominator/common)).ok_or_else(invalid)?;
    let numerator=i128::from(stock.credit_num).checked_mul(right).and_then(|value|value.checked_add(accrued)).ok_or_else(invalid)?;
    let units=numerator/full_den;
    let remainder=numerator%full_den;
    let divisor=gcd(remainder,full_den);
    stock.credit_num=i64::try_from(remainder/divisor).map_err(|_|invalid())?;
    stock.credit_den=i64::try_from(full_den/divisor).map_err(|_|invalid())?;
    let secure_earned=i128::from(stock.phase).checked_mul(i128::from(old.amount_per_cycle)).and_then(|value|value.checked_mul(i128::from(old.secured_percentage))).ok_or_else(invalid)?;
    let secure_den=period.checked_mul(PERCENT).ok_or_else(invalid)?;
    stock.phase=0;
    allocate(stock,old,units,secure_earned,secure_den)
}
fn planet<'a>(definitions:&'a Definitions,row:&SkyhookRow)->Result<&'a infinity_sde::sov_resources::Planet,CallError> {
    definitions.resources.planets.binary_search_by_key(&row.planet_id,|p|p.planet).ok()
        .map(|i|&definitions.resources.planets[i]).ok_or_else(invalid)
}
pub(crate) fn current()->Result<Arc<Definitions>,CallError> {
    lua::current_sov_resources()
}
pub(crate) fn admitted_current()->Result<(Arc<Definitions>,crate::lua::content::OwnedAdmission),CallError> {
    let pin=lua::content_policy(NAMESPACE)?;
    let definitions=pin.sov_infrastructure().cloned().ok_or_else(invalid)?;
    let admission=lua::admit_content(&pin)?;
    Ok((definitions,admission))
}
pub(crate) fn mechanical_current()->Result<(Arc<Definitions>,Option<crate::lua::content::OwnedAdmission>),CallError> {
    if lua::enabled() {
        let (definitions,admission)=admitted_current()?;
        Ok((definitions,Some(admission)))
    } else {Ok((current()?,None))}
}
pub(crate) fn retained(version:&str)->Result<Arc<Definitions>,CallError> {
    lua::retained_sov_resources(version)
}
/// Caller holds the parent skyhook lock. No row save is done here so lifecycle
/// and production become one guarded state transition in the caller transaction.
async fn settle_resolved(ex:&(impl Executor+?Sized),row:&mut SkyhookRow,now:i64,old:&Definitions,current:&Definitions)->Result<bool,CallError> {
    if now<row.settled_at || old.package_version()!=row.definitions_version {return Err(invalid());}
    let elapsed=now-row.settled_at;
    let mut stocks:BTreeMap<_,_>=skyhooks::stocks(ex,row.item_id).await.map_err(db_err)?.into_iter().map(|s|(s.type_id,s)).collect();
    let old_planet=planet(old,row)?;
    for reagent in &old_planet.reagents {
        stocks.entry(reagent.type_id).or_insert(StockRow {item_id:row.item_id,type_id:reagent.type_id,secure:0,surplus:0,phase:0,split_phase:0,credit_num:0,credit_den:1,secure_credit_num:0,secure_credit_den:1});
    }
    let current_version=current.package_version();
    let changed=row.definitions_version!=current_version;
    for stock in stocks.values_mut() {
        if let Some(definition)=old_planet.reagents.iter().find(|r|r.type_id==stock.type_id) {
            if row.active {advance(stock,definition,elapsed)?;}
            if changed {cutover(stock,definition)?;}
        }
    }
    for reagent in &planet(current,row)?.reagents {
        stocks.entry(reagent.type_id).or_insert(StockRow {item_id:row.item_id,type_id:reagent.type_id,secure:0,surplus:0,phase:0,split_phase:0,credit_num:0,credit_den:1,secure_credit_num:0,secure_credit_den:1});
    }
    for stock in stocks.values() {skyhooks::save_stock(ex,stock).await.map_err(db_err)?;}
    row.definitions_version=current.package_version();
    row.settled_at=now;
    Ok(changed)
}
pub(crate) async fn settle_in(ex:&(impl Executor+?Sized),row:&mut SkyhookRow,now:i64,current:&Definitions)->Result<bool,CallError> {
    let old=retained(&row.definitions_version)?;
    settle_resolved(ex,row,now,&old,current).await
}
pub struct PreparedDefinitions { current:Arc<Definitions>, rows:Vec<(SkyhookRow,Arc<Definitions>)>, system:Option<i64>, network:crate::services::workforce::network::Prepared }
impl PreparedDefinitions {
    pub(crate) fn network(&self)->&crate::services::workforce::network::Prepared {&self.network}
    pub(crate) async fn prelock(&self,ex:&(impl Executor+?Sized))->Result<crate::services::workforce::network::Locked,CallError> {
        if !self.network.admit(ex,&[],&[],&[]).await? {return Err(crate::services::sovereignty::stale_error());}
        self.network.prelock(ex).await
    }
}
/// The resolver is an immutable retained catalogue lookup, supplied explicitly
/// because publication may run before the process-global Lua Host is installed.
pub(crate) async fn prepare_all(ex:&(impl Executor+?Sized),current:&Arc<Definitions>,resolve:&(impl Fn(&str)->Result<Arc<Definitions>,CallError>+Sync))->Result<PreparedDefinitions,CallError> {
    prepare_scope(ex,current,resolve,None).await
}
async fn prepare_scope(ex:&(impl Executor+?Sized),current:&Arc<Definitions>,resolve:&(impl Fn(&str)->Result<Arc<Definitions>,CallError>+Sync),system:Option<i64>)->Result<PreparedDefinitions,CallError> {
    let mut rows=Vec::new();
    for row in skyhooks::list(ex,system,None).await.map_err(db_err)? {
        let old=resolve(&row.definitions_version)?;
        rows.push((row,old));
    }
    let seeds=match system {
        Some(system)=>vec![system],
        None=>infinity_storage::dao::sovereignty::structures::snapshots(ex,None,None).await.map_err(db_err)?.into_iter().map(|h|h.system.system_id).chain(rows.iter().map(|(r,_)|r.system_id)).collect(),
    };
    let network=crate::services::workforce::network::Prepared::prepare(ex,&seeds).await?;
    Ok(PreparedDefinitions {current:current.clone(),rows,system,network})
}
pub(crate) async fn apply_all<X:Send>(ex:&(impl Executor+?Sized),outbox:&mut Outbox<X>,prepared:&PreparedDefinitions,now:i64)->Result<(),CallError> {
    let current=skyhooks::list(ex,prepared.system,None).await.map_err(db_err)?;
    if current.iter().map(|r|(r.item_id,r.revision)).ne(prepared.rows.iter().map(|(r,_)|(r.item_id,r.revision))) {return Err(crate::services::sovereignty::stale_error());}
    let mut publications=Vec::with_capacity(prepared.rows.len());
    for (before,old) in &prepared.rows {
        let mut row=skyhooks::lock(ex,before.item_id).await.map_err(db_err)?.ok_or_else(crate::services::sovereignty::stale_error)?;
        if row.revision!=before.revision {return Err(crate::services::sovereignty::stale_error());}
        let changed=settle_resolved(ex,&mut row,now,old,&prepared.current).await?;
        if !skyhooks::save(ex,before,&row).await.map_err(db_err)? {return Err(crate::services::sovereignty::stale_error());}
        row.revision+=1;
        publications.push((row,changed));
    }
    for (row,changed) in publications {
        super::notices::changed_with_definitions(ex,outbox,&row,changed,&prepared.current).await?;
    }
    Ok(())
}
pub(crate) async fn prepare_system(ex:&(impl Executor+?Sized),system:i64)->Result<Option<PreparedDefinitions>,CallError> {
    if skyhooks::list(ex,Some(system),None).await.map_err(db_err)?.is_empty() {return Ok(None);}
    let definitions=current()?;
    Ok(Some(prepare_scope(ex,&definitions,&retained,Some(system)).await?))
}
/// Resource publication obtains all system locks before touching production.
pub(crate) async fn apply_all_locked<X:Send>(ex:&(impl Executor+?Sized),outbox:&mut Outbox<X>,prepared:&PreparedDefinitions,now:i64,locked:crate::services::workforce::network::Locked,sde:&infinity_sde::Sde)->Result<(),CallError> {
    apply_all(ex,outbox,prepared,now).await?;
    reconcile_locked(ex,outbox,prepared,locked,sde).await
}
pub(crate) async fn reconcile_locked<X:Send>(ex:&(impl Executor+?Sized),outbox:&mut Outbox<X>,prepared:&PreparedDefinitions,locked:crate::services::workforce::network::Locked,sde:&infinity_sde::Sde)->Result<(),CallError> {
    locked.reconcile_publication(ex,outbox,sde,&prepared.current).await
}
