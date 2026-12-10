//! Real installed/fuel assets through corporation transfer and Hub self-destruction.
//! Extends the existing campaign player scene; uses production inventory/service
//! operations and its captured calendar deadline, never corrupts durable rows.
use infinity_storage::dao::{items::{self,loading::ItemQuery},sovereignty::structures::HubRow,sov_upgrades as dao};
use crate::services::sov_upgrades::{model::{Resources,UpgradeConfiguration},operations,fuel,queries};
use super::fixture::Fixture;
pub(super) struct Assets {hub:i64,epoch:i64,installed:i64,upgrade_type:i32,fuel_type:i32,amount:i64}
fn resources(f:&Fixture)->Resources{Resources{db:f.resources.db.clone(),sde:f.resources.sde.clone(),world:f.resources.world.clone()}}
pub(super) async fn install(f:&Fixture,hub:&HubRow)->Assets{
    let definitions=crate::lua::current_sov_upgrades().unwrap();
    let definition=definitions.upgrades.iter().find(|d|!d.fuel.is_empty()).expect("published fuel-using upgrade");
    let reagent=&definition.fuel[0];
    let amount=2;
    let source=items::transfers::insert(&f.resources.db,definition.type_id,f.ids.characters[0],f.ids.ships[0],infinity_core::consts::FLAG_CARGO,1).await.unwrap();
    let stock=items::transfers::insert(&f.resources.db,reagent.type_id,f.ids.characters[0],f.ids.ships[0],infinity_core::consts::FLAG_CARGO,amount).await.unwrap();
    operations::process_configuration(resources(f),f.identity(0),hub.structure.item_id,vec![source],vec![UpgradeConfiguration{type_id:definition.type_id,online:false}]).await.unwrap();
    fuel::add(resources(f),f.identity(0),hub.structure.item_id,stock,amount).await.unwrap();
    let installed=dao::upgrades(&f.resources.db,hub.structure.item_id).await.unwrap();
    assert_eq!(installed.len(),1);
    let recon=queries::read_installed_for_recon(&f.resources.db,hub.structure.item_id,hub.system.ownership_epoch).await.unwrap();
    assert_eq!((recon[0].type_id,recon[0].power_state),(definition.type_id,crate::services::sov_upgrades::model::OFFLINE));
    assert!(items::loading::load_items(&f.resources.db,ItemQuery::Ids(&[source,stock])).await.unwrap().is_empty());
    Assets{hub:hub.structure.item_id,epoch:hub.system.ownership_epoch,installed:installed[0].item,upgrade_type:definition.type_id,fuel_type:reagent.type_id,amount}
}
pub(super) async fn transferred(f:&Fixture,assets:&Assets){
    let installed=items::loading::load_items(&f.resources.db,ItemQuery::Id(assets.installed)).await.unwrap().remove(0);
    assert_eq!((installed.owner_id,installed.location_id,installed.quantity),(f.ids.corps[1],assets.hub,1));
}
pub(super) async fn destroyed(f:&Fixture,assets:&Assets)->Vec<(i64,i64,i64)>{
    assert!(dao::read(&f.resources.db,assets.hub).await.unwrap().is_none());
    assert!(queries::read_installed_for_recon(&f.resources.db,assets.hub,assets.epoch).await.is_err());
    let installed=items::loading::load_items(&f.resources.db,ItemQuery::Id(assets.installed)).await.unwrap();
    if let Some(item)=installed.first(){
        assert_ne!(item.location_id,assets.hub);
        assert_eq!((item.type_id,item.quantity,item.owner_id),(assets.upgrade_type,1,f.ids.corps[1]));
        let root=items::loot_rights::root(&f.resources.db,item.location_id).await.unwrap().expect("surviving installed item is real pickup loot");
        assert!(root.rights.unwrap().rights.abandoned);
    }
    // There is no fixed all-drop assertion: every unit uses the shared loss
    // probability. The complete owned scene proves there is no duplicated type
    // quantity and captures the physical result for stale-terminal replay.
    let owned=items::loading::load_items(&f.resources.db,ItemQuery::Owner(f.ids.corps[1])).await.unwrap();
    let fuel:i64=owned.iter().filter(|i|i.type_id==assets.fuel_type).map(|i|i.quantity).sum();
    let upgrades:i64=owned.iter().filter(|i|i.type_id==assets.upgrade_type).map(|i|i.quantity).sum();
    assert!((0..=assets.amount).contains(&fuel));assert!((0..=1).contains(&upgrades));
    let mut physical:Vec<_>=owned.into_iter().map(|i|(i.item_id,i.location_id,i.quantity)).collect();physical.sort_unstable();physical
}
