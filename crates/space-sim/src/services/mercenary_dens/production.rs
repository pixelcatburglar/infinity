//! Bounded offline den settlement over immutable retained policy boundaries.
//! Mirrors mercenaryden infomorph generation. Durable calendar jobs may call this
//! kernel; actor ticks and combat repetitions do not query or write these tables.
use std::{collections::BTreeMap,sync::Arc};
use infinity_storage::{Executor,dao::mercenary_dens::{self,Row}};
use infinity_service::call::{CallError,db_err};
use crate::{db::outbox::Outbox,lua::{self,content::mercenary_dens::Policy}};
use super::{evolution,authority};
use infinity_core::time::filetime_ticks_from_seconds as ticks;
/// SplitMix64's published counter increment and bijective finalizer constants.
const STREAM_INCREMENT:u64=0x9e3779b97f4a7c15;
const STREAM_MULTIPLIERS:[u64;2]=[0xbf58476d1ce4e5b9,0x94d049bb133111eb];
const STREAM_SHIFTS:[u32;3]=[30,27,31];
pub(crate) fn current()->Result<Arc<Policy>,CallError> {lua::current_mercenary_dens()}
/// SplitMix64 is a fixed counter-based stream: no mutable RNG or retry rerolls.
fn draw(seed:i64,ordinal:i64,lower:i64,upper:i64)->i64 {
    let mut value=(seed as u64).wrapping_add((ordinal as u64).wrapping_mul(STREAM_INCREMENT));
    value=(value^(value>>STREAM_SHIFTS[0])).wrapping_mul(STREAM_MULTIPLIERS[0]);
    value=(value^(value>>STREAM_SHIFTS[1])).wrapping_mul(STREAM_MULTIPLIERS[1]);
    value^=value>>STREAM_SHIFTS[2];
    lower+(value%((upper-lower+1) as u64)) as i64
}
fn produce(row:&mut Row,to:i64,inclusive:bool,policy:&Policy) {
    if row.production_paused_at.is_some() || !row.enabled || row.orphaned {row.production_at=to;return;}
    let period=ticks(policy.production_seconds);
    let elapsed=row.production_remainder+to-row.production_at;
    let count=if inclusive {elapsed/period} else {(elapsed-1).max(0)/period};
    let band=evolution::stage(policy,row.development);
    let remaining=(policy.capacity-row.infomorphs).max(0);
    if i128::from(count)*i128::from(band.yield_min)>=i128::from(remaining) {row.infomorphs=row.infomorphs.max(policy.capacity);} else {
        for ordinal in row.production_ordinal..row.production_ordinal+count {
            row.infomorphs=(row.infomorphs+draw(row.production_seed,ordinal,band.yield_min,band.yield_max)).min(policy.capacity);
        }
    }
    row.production_ordinal+=count;
    row.production_remainder=elapsed-count*period;
    row.production_at=to;
}
/// At most the finite evolution-level count plus reinforcement boundaries is
/// visited. Per-hour draws are bounded by remaining capacity / positive yield.
pub(crate) fn advance(row:&mut Row,now:i64,policy:&Policy)->Result<(),CallError> {
    if now<row.production_at || now<row.development_at || now<row.anarchy_at {return Err(authority::refused());}
    loop {
        let mut boundary=now;
        if row.enabled && !row.orphaned && row.evolution_paused_at.is_none() {
            let period=ticks(policy.evolution_seconds);
            let maximum=policy.stages.last().map_or(0,|s|s.maximum);
            if row.development<maximum {boundary=boundary.min(row.development_at+period-row.development_remainder);}
            if row.anarchy<maximum {boundary=boundary.min(row.anarchy_at+period-row.anarchy_remainder);}
        }
        if let Some(until)=row.reinforced_until.filter(|until|*until>=row.production_at) {boundary=boundary.min(until);}
        produce(row,boundary,false,policy);
        evolution::advance(row,boundary,policy);
        if row.reinforced_until==Some(boundary) {super::transitions::set_reinforced(row,None,boundary);}
        produce(row,boundary,true,policy);
        if boundary==now {break;}
    }
    Ok(())
}
#[derive(Clone)]
pub(crate) struct Prepared {
    pub(crate) current:Arc<Policy>,
    rows:Vec<Row>,old:BTreeMap<String,Arc<Policy>>,
    network:crate::services::workforce::network::Prepared,
    resources:Arc<crate::lua::content::sov_infrastructure::Definitions>,
    systems:Vec<i64>,
}
impl Prepared {
    pub(crate) async fn prepare(ex:&(impl Executor+?Sized),systems:&[i64])->Result<Self,CallError> {
        let current=current()?;
        prepare_scope(ex,&current,&lua::retained_mercenary_dens,systems,&crate::services::skyhooks::production::current()?).await
    }
    pub(crate) fn network(&self)->&crate::services::workforce::network::Prepared {&self.network}
    pub(crate) async fn fence(&self,ex:&(impl Executor+?Sized))->Result<(),CallError> {
        let namespace=crate::lua::content::mercenary_dens::NAMESPACE;
        infinity_storage::dao::lua_content::activations::lock_namespace(ex,namespace,false).await.map_err(db_err)?;
        if infinity_storage::dao::lua_content::activations::latest_version(ex,namespace).await.map_err(db_err)?.as_deref()!=Some(self.current.version.as_str()) {return Err(crate::services::sovereignty::stale_error());}
        Ok(())
    }
    pub(crate) async fn admit(&self,ex:&(impl Executor+?Sized),alliances:&[i64],corporations:&[i64],characters:&[i64])->Result<bool,CallError> {
        self.fence(ex).await?;
        self.network.admit(ex,alliances,corporations,characters).await
    }
    pub(crate) async fn prelock(&self,ex:&(impl Executor+?Sized))->Result<crate::services::workforce::network::Locked,CallError> {self.network.prelock(ex).await}
    pub(crate) async fn reconcile<X:Send>(&self,locked:crate::services::workforce::network::Locked,ex:&(impl Executor+?Sized),outbox:&mut Outbox<X>,sde:&infinity_sde::Sde)->Result<(),CallError> {locked.reconcile(ex,outbox,sde,&self.resources).await}
}
async fn prepare_scope(ex:&(impl Executor+?Sized),current:&Arc<Policy>,resolve:&(impl Fn(&str)->Result<Arc<Policy>,CallError>+Sync),systems:&[i64],resources:&Arc<crate::lua::content::sov_infrastructure::Definitions>)->Result<Prepared,CallError> {
    let rows=mercenary_dens::in_systems(ex,systems).await.map_err(db_err)?;
    let mut old=BTreeMap::new();
    for row in &rows {if !old.contains_key(&row.content_version) {old.insert(row.content_version.clone(),resolve(&row.content_version)?);}}
    let seeds=if systems.is_empty() {rows.iter().map(|r|r.system_id).collect()} else {systems.to_vec()};
    let network=crate::services::workforce::network::Prepared::prepare(ex,&seeds).await?;
    Ok(Prepared {current:current.clone(),rows,old,network,resources:resources.clone(),systems:systems.to_vec()})
}
pub(crate) async fn prepare_all_with_resources(ex:&(impl Executor+?Sized),current:&Arc<Policy>,resolve:&(impl Fn(&str)->Result<Arc<Policy>,CallError>+Sync),resources:&Arc<crate::lua::content::sov_infrastructure::Definitions>)->Result<Prepared,CallError> {prepare_scope(ex,current,resolve,&[],resources).await}
pub(crate) async fn prepare_system(ex:&(impl Executor+?Sized),system:i64)->Result<Option<Prepared>,CallError> {
    if mercenary_dens::list(ex,Some(system),None).await.map_err(db_err)?.is_empty() {return Ok(None);}
    Ok(Some(Prepared::prepare(ex,&[system]).await?))
}
/// Caller already owns network system locks, then the den lock; save and
/// workforce reconciliation belong to that same surrounding transaction.
pub(crate) async fn settle_locked<X:Send>(ex:&(impl Executor+?Sized),_outbox:&mut Outbox<X>,row:&mut Row,now:i64,prepared:&Prepared)->Result<bool,CallError> {
    let old=prepared.old.get(&row.content_version).or_else(||(row.content_version==prepared.current.version).then_some(&prepared.current)).ok_or_else(authority::refused)?;
    if row.production_at<row.activation_at && row.activation_at<=now {
        let at=row.activation_at;
        advance(row,at,old)?;
        let online=infinity_storage::dao::skyhooks::read(ex,row.skyhook_id).await.map_err(db_err)?.is_some_and(|hook|hook.active);
        super::transitions::set_enabled(row,online,at);
    }
    advance(row,now,old)?;
    let changed=row.content_version!=prepared.current.version;
    if changed {
        // Preserve fractional progress when authored periods change.
        row.development_remainder=(i128::from(row.development_remainder)*i128::from(prepared.current.evolution_seconds)/i128::from(old.evolution_seconds)) as i64;
        row.anarchy_remainder=(i128::from(row.anarchy_remainder)*i128::from(prepared.current.evolution_seconds)/i128::from(old.evolution_seconds)) as i64;
        row.production_remainder=(i128::from(row.production_remainder)*i128::from(prepared.current.production_seconds)/i128::from(old.production_seconds)) as i64;
        row.content_version=prepared.current.version.clone();
    }
    row.anarchy_workforce_percent=evolution::stage(&prepared.current,row.anarchy).workforce_percent;
    Ok(changed)
}
pub(crate) async fn apply_all<X:Send>(ex:&(impl Executor+?Sized),outbox:&mut Outbox<X>,prepared:&Prepared,now:i64)->Result<(),CallError> {
    let actual=mercenary_dens::in_systems(ex,&prepared.systems).await.map_err(db_err)?;
    if actual!=prepared.rows {return Err(crate::services::sovereignty::stale_error());}
    let parents=prepared.rows.iter().map(|row|row.skyhook_id).collect::<std::collections::BTreeSet<_>>();
    for parent in parents {infinity_storage::dao::skyhooks::lock(ex,parent).await.map_err(db_err)?;}
    for expected in &prepared.rows {
        let mut row=mercenary_dens::lock(ex,expected.item_id).await.map_err(db_err)?.ok_or_else(authority::not_found)?;
        let changed=settle_locked(ex,outbox,&mut row,now,prepared).await?;
        if !mercenary_dens::save(ex,expected,&row).await.map_err(db_err)? {return Err(authority::refused());}row.revision+=1;
        super::deadlines::schedule_with_policy(ex,&row,&prepared.current).await?;
        outbox.mercenary_den(row.clone(),prepared.current.clone());
        let projection=super::queries::project_with_resources(ex,row,prepared.current.clone(),&prepared.resources).await?;
        super::notices::evolution(outbox,&projection)?;
        if changed {super::notices::definitions(outbox,&projection)?;}
    }
    Ok(())
}
pub(crate) async fn apply_all_locked<X:Send>(ex:&(impl Executor+?Sized),outbox:&mut Outbox<X>,prepared:&Prepared,now:i64,locked:crate::services::workforce::network::Locked,sde:&infinity_sde::Sde)->Result<(),CallError> {
    apply_all(ex,outbox,prepared,now).await?;
    prepared.reconcile(locked,ex,outbox,sde).await
}
