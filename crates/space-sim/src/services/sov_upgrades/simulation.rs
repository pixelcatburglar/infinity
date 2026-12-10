//! Exact fixed-point fuel segments and committed online source publication.
//! FILETIME-unit debt survives Get/Add and restart; only real exhaustion ends a
//! segment. Resource changes settle the old committed budget before reallocating.
use std::{collections::BTreeMap,sync::Arc};
use infinity_storage::{Executor,dao::{sov_upgrades as dao,sovereignty::structures::HubRow}};
use infinity_service::call::{CallError,db_err};
use infinity_core::consts::FILETIME_HOUR;
use crate::{db::outbox::Outbox,lua::content::sov_upgrades::Definitions};
use super::{allocation::{self,AllocationCause},model::{ONLINE,UpgradeEffectsSnapshot},authority};
pub(crate) struct State {pub row:dao::Infrastructure,pub upgrades:Vec<dao::Upgrade>,pub fuels:BTreeMap<i32,dao::Fuel>,pub definitions:Arc<Definitions>}
impl State {
    pub(crate) async fn load(ex:&(impl Executor+?Sized),hub:i64)->Result<Option<Self>,CallError> {
        let Some(row)=dao::read(ex,hub).await.map_err(db_err)? else{return Ok(None)};
        let definitions=crate::lua::retained_sov_upgrades(&row.definition_version)?;
        let upgrades=dao::upgrades(ex,hub).await.map_err(db_err)?;
        let fuels=dao::fuels(ex,hub).await.map_err(db_err)?.into_iter().map(|f|(f.type_id,f)).collect();
        Ok(Some(Self{row,upgrades,fuels,definitions}))
    }
    /// Next exact representable exhaustion tick. Arithmetic uses i128, so a
    /// long downtime cannot overflow the product of FILETIME ticks and rate.
    pub(crate) fn next_due(&self)->Option<i64> {
        self.fuels.values().filter(|f|f.rate>0).map(|f| {
            let remaining=i128::from(f.amount)*i128::from(FILETIME_HOUR)-i128::from(f.debt);
            let ticks=(remaining+i128::from(f.rate)-1)/i128::from(f.rate);
            self.row.settled_at.saturating_add(i64::try_from(ticks).unwrap_or(i64::MAX))
        }).min()
    }
    pub(crate) fn settle(&mut self,now:i64) {
        let end=now.max(self.row.settled_at);
        if self.row.frozen {self.row.settled_at=end;return;}
        while self.row.settled_at<end {
            let through=self.next_due().unwrap_or(end).min(end).max(self.row.settled_at);
            let elapsed=i128::from(through-self.row.settled_at);
            for fuel in self.fuels.values_mut().filter(|f|f.rate>0) {
                let debt=i128::from(fuel.debt)+elapsed*i128::from(fuel.rate);
                let available=i128::from(fuel.amount)*i128::from(FILETIME_HOUR);
                if debt>=available {fuel.amount=0;fuel.debt=0;} else {
                    fuel.amount-=i64::try_from(debt/i128::from(FILETIME_HOUR)).expect("bounded fuel quotient");
                    fuel.debt=i64::try_from(debt%i128::from(FILETIME_HOUR)).expect("bounded fuel remainder");
                }
            }
            self.row.settled_at=through;
            self.allocate(AllocationCause::External);
            if through==end {break;}
        }
    }
    pub(crate) fn allocate(&mut self,cause:AllocationCause) {
        if self.row.frozen {
            for fuel in self.fuels.values_mut(){fuel.rate=0;}
            self.row.power_allocated=0;self.row.workforce_allocated=0;return;
        }
        let allocated=allocation::allocate(&self.definitions,&mut self.upgrades,&mut self.fuels,self.row.power,self.row.workforce,cause);
        self.row.power_allocated=allocated.power;self.row.workforce_allocated=allocated.workforce;
    }
    pub(crate) async fn persist<X:Send>(&mut self,ex:&(impl Executor+?Sized),outbox:&mut Outbox<X>,hub:&HubRow,configured:bool)->Result<(),CallError> {
        let previous=self.row.effects_revision;self.row.effects_revision+=1;
        for fuel in self.fuels.values(){dao::save_fuel(ex,fuel).await.map_err(db_err)?;}
        for upgrade in &self.upgrades{dao::save_upgrade(ex,upgrade).await.map_err(db_err)?;}
        if !dao::save(ex,&self.row,previous).await.map_err(db_err)? {return Err(authority::refused());}
        let online=if self.row.frozen {Vec::new()}else{self.upgrades.iter().filter(|u|u.power_state==ONLINE).map(|u|u.type_id).collect()};
        let site_clocks=crate::space::upgrade_effects::sites::synchronize(ex,self.row.hub,self.row.epoch,&self.definitions,&online,self.row.settled_at).await?;
        outbox.sov_upgrades(UpgradeEffectsSnapshot{hub:self.row.hub,system:hub.system.system_id,epoch:self.row.epoch,effects_revision:self.row.effects_revision,definitions:self.definitions.clone(),online,site_clocks});
        super::notices::changed(ex,outbox,hub,self,configured).await?;
        super::deadlines::schedule(ex,self).await
    }
}
/// Called by the sole workforce reconciler after every route is committed.
pub(crate) async fn reconcile<X:Send>(ex:&(impl Executor+?Sized),outbox:&mut Outbox<X>,hub:&HubRow,sde:&infinity_sde::Sde,resources:Option<&Arc<crate::lua::content::sov_infrastructure::Definitions>>)->Result<(),CallError> {
    let Some(mut state)=State::load(ex,hub.structure.item_id).await? else{return Ok(())};
    let now=infinity_core::time::filetime_now();state.settle(now);
    if state.row.epoch!=hub.system.ownership_epoch || hub.system.alliance_id.is_none() || hub.system.claim_corporation_id!=Some(hub.owner_id) {
        state.row.epoch=hub.system.ownership_epoch;state.row.frozen=true;state.row.fuel_acl=None;
        for u in &mut state.upgrades{u.configured_online=false;u.power_state=super::model::OFFLINE;u.startup_paid=false;}
    } else if let Some(resources)=resources {
        let star=sde.map.celestials(hub.system.system_id).find_map(|c|resources.resources.stars.binary_search_by_key(&c.item_id,|s|s.star).ok().map(|i|resources.resources.stars[i].power)).ok_or_else(authority::refused)?;
        let (power,workforce)=crate::services::skyhooks::queries::local_harvest(ex,hub.system.system_id,resources).await?;
        let (_,network)=crate::services::workforce::network::read(ex,hub).await?;
        state.row.power=star.checked_add(power).ok_or_else(authority::refused)?;
        state.row.workforce=match network {
            crate::services::workforce::model::State::Import{sources}=>sources.into_iter().try_fold(workforce,|total,(_,amount)|total.checked_add(amount)).ok_or_else(authority::refused)?,
            crate::services::workforce::model::State::Export{amount,..}=>workforce.saturating_sub(amount),
            _=>workforce,
        };
    } else {return Err(authority::refused());}
    state.allocate(AllocationCause::External);state.persist(ex,outbox,hub,false).await
}
