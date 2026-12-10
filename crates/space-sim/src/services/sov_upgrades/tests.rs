//! Minimal deterministic checks of the exact fuel/allocation kernels.
//! Real inventory, ACL, gateway and outbox acceptance lives in the path-mounted
//! gateway_flow scene and uses the shared sovereignty player fixture.
use std::{collections::BTreeMap,sync::Arc};
use infinity_storage::dao::sov_upgrades::{Infrastructure,Upgrade,Fuel};
use crate::lua::content::sov_upgrades::{Definitions,UpgradeDefinition,FuelRequirement};
use super::{model::*,allocation::{self,AllocationCause},simulation::State};
fn definitions()->Arc<Definitions>{Arc::new(Definitions{version:"synthetic".into(),sources:vec!["synthetic fixture".into()],drone_regions:Vec::new(),drone_faction:1,upgrades:vec![UpgradeDefinition{type_id:1,power_required:1,power_produced:0,workforce_required:0,workforce_produced:0,fuel:vec![FuelRequirement{type_id:2,per_hour:1,startup:1}],mutually_exclusive_group:None,effects:Vec::new()}]})}
fn state()->State{State{row:Infrastructure{hub:1,epoch:1,fuel_acl:None,settled_at:0,effects_revision:0,definition_version:"synthetic".into(),frozen:false,power:1,workforce:0,power_allocated:1,workforce_allocated:0},upgrades:vec![Upgrade{hub:1,type_id:1,item:1,priority:0,configured_online:true,power_state:ONLINE,startup_paid:true}],fuels:BTreeMap::from([(2,Fuel{hub:1,type_id:2,amount:2,debt:0,rate:1})]),definitions:definitions()}}
#[test]
fn reads_and_small_deposits_preserve_exact_burn_debt(){
    let hour=infinity_core::consts::FILETIME_HOUR;
    let mut repeated=state();let mut single=state();
    repeated.settle(hour/3);repeated.fuels.get_mut(&2).unwrap().amount+=1;
    repeated.settle(2*hour/3);repeated.settle(hour);
    single.fuels.get_mut(&2).unwrap().amount+=1;single.settle(hour);
    assert_eq!((repeated.fuels[&2].amount,repeated.fuels[&2].debt),(single.fuels[&2].amount,single.fuels[&2].debt));
    assert_eq!((repeated.fuels[&2].amount,repeated.fuels[&2].debt),(2,0));
}
#[test]
fn player_resource_loss_requires_payment_but_external_low_recovers_free(){
    let mut player=state();let mut external=state();
    allocation::allocate(&player.definitions,&mut player.upgrades,&mut player.fuels,0,0,AllocationCause::PlayerConfiguration);
    external.row.power=0;external.allocate(AllocationCause::External);
    assert_eq!(player.upgrades[0].power_state,OFFLINE);assert_eq!(external.upgrades[0].power_state,LOW);
    player.upgrades[0].configured_online=true;player.allocate(AllocationCause::PlayerConfiguration);
    external.row.power=1;external.allocate(AllocationCause::External);
    assert_eq!(player.fuels[&2].amount,1);assert_eq!(external.fuels[&2].amount,2);
    assert_eq!(player.upgrades[0].power_state,ONLINE);assert_eq!(external.upgrades[0].power_state,ONLINE);
}
