//! Priority-forward local allocation over the committed workforce budget.
//! Mirrors hubUtil preview, with typed player/external causes for paid restarts.
//! Conversion output is appended only after admission, never exported by routing.
use std::collections::BTreeMap;
use infinity_storage::dao::sov_upgrades::{Upgrade,Fuel};
use crate::lua::content::sov_upgrades::Definitions;
use super::model::{OFFLINE,ONLINE,LOW,PENDING};
#[derive(Clone,Copy,PartialEq,Eq)]
pub(crate) enum AllocationCause {PlayerConfiguration,External}
#[derive(Default)]
pub(crate) struct Allocation {pub power:i64,pub workforce:i64}
pub(crate) fn allocate(definitions:&Definitions,upgrades:&mut [Upgrade],fuels:&mut BTreeMap<i32,Fuel>,power:i64,workforce:i64,cause:AllocationCause)->Allocation {
    let (mut power,mut workforce)=(i128::from(power),i128::from(workforce));
    let mut result=Allocation::default();
    for fuel in fuels.values_mut() {fuel.rate=0;}
    for upgrade in upgrades {
        if !upgrade.configured_online {upgrade.power_state=OFFLINE;upgrade.startup_paid=false;continue;}
        if upgrade.power_state==OFFLINE && cause==AllocationCause::External {continue;}
        let Some(definition)=definitions.upgrade(upgrade.type_id) else {upgrade.power_state=LOW;continue;};
        let resources=i128::from(definition.power_required)<=power && i128::from(definition.workforce_required)<=workforce;
        let paid=upgrade.startup_paid;
        let fuel_ok=definition.fuel.iter().all(|requirement| {
            let fuel=fuels.get(&requirement.type_id);
            let startup=if paid {0}else{requirement.startup};
            fuel.is_some_and(|fuel| fuel.amount>=startup && (fuel.amount>startup || fuel.debt==0) && (requirement.per_hour==0 || fuel.amount>startup))
                || startup==0 && requirement.per_hour==0
        });
        if !resources || !fuel_ok {
            if cause==AllocationCause::PlayerConfiguration && upgrade.power_state==ONLINE {
                upgrade.power_state=OFFLINE;upgrade.configured_online=false;upgrade.startup_paid=false;
            } else {upgrade.power_state=if paid {LOW}else{PENDING};}
            continue;
        }
        for requirement in &definition.fuel {
            if let Some(fuel)=fuels.get_mut(&requirement.type_id) {
                if !paid {fuel.amount-=requirement.startup;}
                fuel.rate+=requirement.per_hour;
            }
        }
        upgrade.startup_paid=true;upgrade.power_state=ONLINE;
        power-=i128::from(definition.power_required);workforce-=i128::from(definition.workforce_required);
        result.power+=definition.power_required;result.workforce+=definition.workforce_required;
        power+=i128::from(definition.power_produced);workforce+=i128::from(definition.workforce_produced);
    }
    result
}
