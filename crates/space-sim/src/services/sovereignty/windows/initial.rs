//! Current-day window preparation for a new claim, committed with that claim.
//! Uses the same retained index projection and authored window planner as the
//! previous-prime freeze. No prior-day activation or window is fabricated.
use std::sync::Arc;
use infinity_storage::{Executor,dao::sovereignty::{policy::PolicyRow,systems::SystemRow,windows::{self,WindowRow}}};
use infinity_service::call::{db_err,CallError};
use crate::{dao::sovereignty::development, lua::{self,content::PinnedPolicy,RetainedPolicies}};
use super::super::{Resources,indices::{activation::PolicyHistory,rules}};

pub(crate) struct Prepared {
    row:WindowRow,
    history:Arc<PolicyHistory>,
    retained:RetainedPolicies,
    development:Option<development::DevelopmentRow>,
}

pub(crate) async fn prepare(resources:&Resources,pin:&PinnedPolicy,system:&SystemRow,capital:&PolicyRow,now:i64)->Result<Prepared,CallError> {
    let retained=lua::retained_policies()?;
    let (history,_)=super::super::indices::query::read_views(&resources.db,&resources.sde,&retained,Some(&[system.system_id]),now).await?;
    let development=development::read(&resources.db,system.system_id).await.map_err(db_err)?;
    let view=rules::project(development.as_ref(),Some(system),Some(capital),&history,system.system_id,now)?;
    let row=super::plan_row(pin,system,capital,infinity_core::time::filetime_day_start(now),now,view.defense_multiplier,super::index_version(&history,now)?)?;
    Ok(Prepared {row,history,retained,development})
}

impl Prepared {
    /// Acquire the same namespace/version fence before organization and claim locks.
    pub(crate) async fn prelock(&self,ex:&(impl Executor+?Sized))->Result<(),CallError> {
        infinity_storage::dao::lua_content::activations::lock_namespace(ex,lua::content::indices::NAMESPACE,false).await.map_err(db_err)?;
        if !self.retained.is_current(lua::content::indices::NAMESPACE,self.history.identities.last().map(|row|row.ordinal)) {return Err(super::super::stale_error());}
        Ok(())
    }
    /// The surrounding transaction already wrote and guarded the new claim and policy.
    pub(crate) async fn apply(&self,ex:&(impl Executor+?Sized),system:&SystemRow,capital:&PolicyRow)->Result<Vec<WindowRow>,CallError> {
        let now=self.row.frozen_at;
        let segment=self.history.segment_at(now).ok_or_else(super::super::stale_error)?;
        let initial_at=(now-now.rem_euclid(segment.definitions.decay_interval_ticks)).max(segment.starts_at);
        development::ensure(ex,system.system_id,initial_at,segment.ordinal,self.history.identities.as_slice()).await.map_err(db_err)?;
        let current=development::lock(ex,system.system_id).await.map_err(db_err)?.ok_or_else(super::super::stale_error)?;
        if self.development.as_ref().is_some_and(|expected|expected!=&current) {return Err(super::super::stale_error());}
        let view=rules::project(Some(&current),Some(system),Some(capital),&self.history,system.system_id,now)?;
        if system.system_id!=self.row.system_id || system.ownership_epoch!=self.row.ownership_epoch
            || view.defense_multiplier!=self.row.adm || (capital.current_capital_system==Some(system.system_id))!=self.row.capital
            || capital.current_prime_hour!=Some(self.row.prime_hour) {return Err(super::super::stale_error());}
        if windows::insert(ex,&self.row).await.map_err(db_err)? {
            super::boundary::schedule(ex,&self.row).await?;
            Ok(vec![self.row.clone()])
        } else {Ok(Vec::new())}
    }
}
