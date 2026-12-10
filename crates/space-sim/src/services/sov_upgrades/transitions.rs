//! Hub terminal asset settlement before the sole sovereignty deletion kernel.
//! Neutralization instead uses workforce reconciliation to settle and freeze.
//! Destruction uses the shared per-unit ship-loss chance and a frozen seed;
//! indivisible fuel rounds terminal burn upward before its surviving units roll.
use infinity_storage::{Executor,dao::{sov_upgrades as dao,items,sovereignty::structures::HubRow}};
use infinity_service::call::{CallError,db_err};
use crate::{db::outbox::Outbox,space::World,services::inventory::persistent_debris::{self,DropSource}};
use super::{authority,simulation::State};
/// The same sampled inputs survive every database and stale-plan retry.
#[derive(Clone,Copy)]
pub(crate) struct DropPlan {seed:u64,probability:f64}
pub(crate) fn prepare_drop()->Result<DropPlan,CallError> {
    let pin=crate::lua::content_policy("ship_loss")?;
    Ok(DropPlan{seed:crate::handshake::random_u64(),probability:pin.ship_loss().ok_or_else(authority::refused)?.drop_probability()})
}
/// Separate fuel streams from positive physical-item IDs in the frozen draw.
const FUEL_DRAW_DOMAIN:u64=1_u64<<63;
pub(crate) async fn destroy<X:Send>(ex:&(impl Executor+?Sized),outbox:&mut Outbox<X>,world:&std::sync::Arc<World>,hub:&HubRow,now:i64,drop:DropPlan)->Result<(),CallError>{
    let Some(mut state)=State::load(ex,hub.structure.item_id).await? else{return Ok(())};
    state.settle(now);
    let requests:Vec<_>=state.upgrades.iter().map(|u|items::parent_locks::LockRequest{item_id:u.item,strength:items::parent_locks::LockStrength::Update}).collect();
    let _items=infinity_service::items::custody::lock_items(ex,world.sde(),&requests,&[]).await?;
    let amounts:Vec<_>=state.fuels.values().filter_map(|f|{
        let whole=f.amount-i64::from(f.debt>0);
        let surviving=crate::services::ship::loss::drops::dropped_units(drop.seed,FUEL_DRAW_DOMAIN|f.type_id as u64,whole,drop.probability);
        (surviving>0).then_some((i64::from(f.type_id),surviving))
    }).collect();
    let mut surviving=Vec::new();let mut destroyed=std::collections::BTreeMap::new();
    for upgrade in &state.upgrades {
        if crate::services::ship::loss::drops::dropped_units(drop.seed,upgrade.item as u64,1,drop.probability)==1 {
            surviving.push(upgrade.item);
        }else{
            if !dao::remove_upgrade(ex,state.row.hub,upgrade.type_id,upgrade.item).await.map_err(db_err)? {return Err(authority::refused());}
            destroyed.insert(upgrade.item,items::quantities::QuantityChange{type_id:upgrade.type_id,expected_quantity:1,quantity:None,owner_id:hub.owner_id,location_id:hub.structure.item_id,flag_id:0,singleton:true});
        }
    }
    if !items::quantities::apply(ex,&destroyed).await.map_err(db_err)? {return Err(authority::refused());}
    if !amounts.is_empty() || !surviving.is_empty(){
        let position=[hub.x.ok_or_else(authority::refused)?,hub.y.ok_or_else(authority::refused)?,hub.z.ok_or_else(authority::refused)?];
        let root=persistent_debris::create_drop(ex,world.sde(),DropSource{item:hub.structure.item_id,corporation:hub.owner_id,system:hub.system.system_id,type_id:hub.type_id},position,now,&amounts,false,None).await?;
        for item in surviving {
            if !items::sov_upgrades::release(ex,item,hub.structure.item_id,root).await.map_err(db_err)? {return Err(authority::refused());}
        }
        outbox.persistent_debris(world.clone(),hub.system.system_id,root);
    }
    state.upgrades.clear();
    // Publish the empty source before deleting its durable parent. The next
    // epoch fences both late publications and site-clock ownership.
    state.row.epoch=hub.system.ownership_epoch+1;state.row.frozen=true;
    state.allocate(super::allocation::AllocationCause::External);
    state.persist(ex,outbox,hub,false).await?;
    dao::cancel_jobs(ex,hub.structure.item_id).await.map_err(db_err)?;
    Ok(())
}
