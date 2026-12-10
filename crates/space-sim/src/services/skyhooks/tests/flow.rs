//! Real orbital deployment, Hub claim, paid acquisition and secure extraction.
//! Shares the production-host Hub fixture; activation and production use actual
//! elapsed wall time, never a future timestamp or direct skyhook-row seed.
use super::{fixture::Fixture,scenarios,skyhook_fixture};
use infinity_core::{consts::{FLAG_CARGO,FLAG_FLEET_HANGAR,ACCOUNT_CASH},time::filetime_now,isk::IskAmount};
use infinity_storage::dao::{skyhooks,items::{self,loading::ItemQuery},access_groups,wallets};
use crate::{services::{skyhooks as service,sovereignty::deploy::{self,DeployRequest}},db::outbox::{Outbox,dispatch_world}};
pub(super) async fn run(f:&Fixture) {
    let (r,item)=skyhook_fixture::deploy(f,2).await;
    let (_,capacity_item)=skyhook_fixture::deploy_capacity(f,2).await;
    let definitions=service::production::current().unwrap();
    let initial=skyhooks::read(&r.db,item).await.unwrap().unwrap();
    let planet=definitions.resources.planets.iter().find(|planet|planet.planet==initial.planet_id).unwrap();
    let policy=crate::lua::content_policy(crate::lua::content::skyhooks::NAMESPACE).unwrap();
    let rules=policy.skyhooks().unwrap();
    let mut notices=skyhook_fixture::online(f,0);
    // First persistent infrastructure exists before this real Hub claim.
    let hub=deploy::deploy(f.resources.clone(),f.identity(0),DeployRequest {source_item_id:f.ids.sources[0],quantity:1,whose_behalf:None}).await.unwrap().item_id;
    scenarios::claim_for(f,hub,0).await;
    assert_eq!(skyhooks::read(&r.db,item).await.unwrap().unwrap().corporation_id,f.ids.corps[2]);
    let acl_character=f.ids.characters[0];
    let record_access_group=f.access_group_recorder();
    let acl=r.db.transaction(|tx,_:&mut ()| {
        let record_access_group=record_access_group.clone();
        Box::pin(async move {
            let group=access_groups::create(tx,acl_character,"orbital-flow","").await?;
            access_groups::set_member(tx,group.group_id,acl_character,infinity_social::access_groups::ADMIN).await?;
            record_access_group(group.group_id)?;
            Ok::<_,infinity_storage::Error>(group)
        })
    },|group,()|async move {Ok(group)}).await.unwrap();
    let fee=IskAmount::from_whole_isk(i128::from(rules.acquire_fee_isk)).unwrap();
    assert!(service::ownership::acquire(r.clone(),f.identity(0),vec![item],Some(acl.group_id)).await.is_err());
    wallets::corporations::credit(&r.db,f.ids.corps[0],ACCOUNT_CASH,fee).await.unwrap();
    let harvest_before_acquire=service::queries::local_harvest(&r.db,initial.system_id,&definitions).await.unwrap();
    assert_eq!(service::ownership::acquire(r.clone(),f.identity(0),vec![item],Some(acl.group_id)).await.unwrap(),vec![item]);
    assert_eq!(service::queries::local_harvest(&r.db,initial.system_id,&definitions).await.unwrap(),harvest_before_acquire);
    assert_eq!(wallets::corporations::balance(&r.db,f.ids.corps[0],ACCOUNT_CASH).await.unwrap(),IskAmount::ZERO);
    let journal=wallets::journal::list(&r.db,f.ids.corps[0],Some(ACCOUNT_CASH),wallets::journal::Period::Since(0)).await.unwrap();
    assert_eq!(journal.iter().filter(|entry|entry.reference_id==item).count(),1);
    assert_eq!(journal.iter().find(|entry|entry.reference_id==item).unwrap().amount,fee.checked_neg().unwrap());
    assert!(service::ownership::acquire(r.clone(),f.identity(0),vec![item],Some(acl.group_id)).await.unwrap().is_empty());
    let owned=skyhooks::read(&r.db,item).await.unwrap().unwrap();
    assert_eq!(owned.corporation_id,f.ids.corps[0]);assert_eq!(owned.take_acl,Some(acl.group_id));
    for id in [Some(item),owned.silo_id].into_iter().flatten() {
        let row=items::loading::load_items(&r.db,ItemQuery::Id(id)).await.unwrap().pop().unwrap();
        assert_eq!(row.owner_id,f.ids.corps[0]);
    }
    while let Ok(_) = notices.try_recv() {}
    let active=skyhook_fixture::activate(&r,item).await;
    let mut first_activation=Vec::new();
    while let Ok((event,args))=notices.try_recv() {if event=="OnSkyhookFirstActivation" {first_activation.push(args);}}
    assert_eq!(first_activation,vec![vec![marshal::Value::Int(item),marshal::Value::Int(active.planet_id)]]);
    let capacity_active=skyhook_fixture::activate(&r,capacity_item).await;
    let capacity_first:Vec<_>=std::iter::from_fn(||notices.try_recv().ok()).filter_map(|(event,args)|(event=="OnSkyhookFirstActivation").then_some(args)).collect();
    assert_eq!(capacity_first,vec![vec![marshal::Value::Int(capacity_item),marshal::Value::Int(capacity_active.planet_id)]],"local non-owner must receive the real first-activation refresh");
    let capacity_planet=definitions.resources.planets.iter().find(|planet|planet.planet==capacity_active.planet_id).unwrap();
    assert!(capacity_planet.power>0 || capacity_planet.workforce>0);
    assert_eq!(capacity_active.corporation_id,f.ids.corps[2],"non-allied active orbital must contribute its actual potential");
    let expected_harvest=(planet.power+capacity_planet.power,planet.workforce+capacity_planet.workforce);
    assert_eq!(service::queries::local_harvest(&r.db,active.system_id,&definitions).await.unwrap(),expected_harvest);
    service::ownership::transfer(r.clone(),f.identity(2),capacity_item,f.ids.corps[2],f.ids.corps[1]).await.unwrap();
    assert_eq!(service::queries::local_harvest(&r.db,active.system_id,&definitions).await.unwrap(),expected_harvest);
    f.install_pilot(1,0,[capacity_active.x,capacity_active.y,capacity_active.z]).await;
    service::ownership::transfer(r.clone(),f.identity(1),capacity_item,f.ids.corps[1],f.ids.corps[2]).await.unwrap();
    assert_eq!(service::queries::local_harvest(&r.db,active.system_id,&definitions).await.unwrap(),expected_harvest);
    let reagent=&planet.reagents[0];
    while let Ok(_) = notices.try_recv() {}
    skyhook_fixture::modify(f,&r,item,3,5).await;
    let projected=service::queries::get(r.clone(),f.identity(0),item).await.unwrap();
    assert_eq!(projected.stocks[0].secure,3);
    assert_eq!(projected.stocks[0].surplus,5);
    let ordinary=crate::services::tests::fixture::create(&r.db).await.unwrap();
    let (sender,_receiver)=tokio::sync::mpsc::unbounded_channel();
    r.world.register_pilot(ordinary.character,sender);
    r.world.set_online_session(ordinary.character,Some(infinity_core::session::OnlineSession { corp_account_key: None,
        character_id:ordinary.character,user_id:Some(ordinary.account),session_id:ordinary.character,
        ship_id:None,station_id:None,system_id:Some(active.system_id),corporation_id:Some(1),
        alliance_id:None,faction_id:None,fleet_id:None,role:0,corporation_role:0,
    }));
    let gateway=crate::gateway::Gateway::new(r.db.clone(),r.world.clone(),std::sync::Arc::new(infinity_config::Config::default()));
    crate::gateway::skyhooks::tests::ordinary_admin_refusals(&gateway,ordinary.account,ordinary.character,item,active.silo_id.unwrap()).await;
    r.world.unregister_pilot_generation(ordinary.character,Some(ordinary.character));
    crate::services::tests::fixture::cleanup(&r.db,ordinary).await.unwrap();
    f.install_pilot(0,0,[active.x,active.y,active.z]).await;
    f.install_pilot(2,0,[active.x+infinity_core::consts::DRONE_SCOOP_RANGE*10.0,active.y,active.z]).await;
    let out_of_range=skyhooks::stocks(&r.db,item).await.unwrap();
    assert!(service::storage::extract(r.clone(),f.identity(2),item,FLAG_CARGO,1).await.is_err());
    assert_eq!(skyhooks::stocks(&r.db,item).await.unwrap(),out_of_range);
    f.install_pilot(2,0,[active.x,active.y,active.z]).await;
    let before=skyhooks::stocks(&r.db,item).await.unwrap();
    assert!(service::storage::extract(r.clone(),f.identity(0),item,FLAG_FLEET_HANGAR,1).await.is_err());
    assert!(service::storage::extract(r.clone(),f.identity(2),item,FLAG_CARGO,1).await.is_err());
    assert_eq!(skyhooks::stocks(&r.db,item).await.unwrap(),before);
    let type_id=i32::try_from(reagent.type_id).unwrap();
    let sde=r.sde.clone();let ids=f.ids;
    let (capacity,used)=r.db.transaction(|tx,_:&mut ()| {let sde=sde.clone();Box::pin(async move {
        let (capacity,used,_hull)=crate::services::inventory::hold_storage::capacity(tx,&sde,ids.characters[0],ids.ships[0],FLAG_CARGO).await.unwrap().unwrap();
        Ok::<_,infinity_service::call::CallError>((capacity,used))
    })},|value,()|async move {Ok(value)}).await.unwrap();
    let crate::services::inventory::holds::CapacityLimit::Finite(capacity)=capacity else {panic!("real fixture ship must have finite cargo");};
    let volume=infinity_service::item_volume::item_volume(&r.sde,type_id,false,1,None).unwrap();
    assert!(volume>0.0 && capacity.is_finite() && used<=capacity);
    let filling=((capacity-used)/volume).floor() as i64;
    let filled=if filling>0 {Some(items::transfers::insert(&r.db,type_id,f.ids.characters[0],f.ids.ships[0],FLAG_CARGO,filling).await.unwrap())} else {None};
    assert!(service::storage::extract(r.clone(),f.identity(0),item,FLAG_CARGO,1).await.is_err());
    assert_eq!(skyhooks::stocks(&r.db,item).await.unwrap(),before);
    if let Some(filled)=filled {
        let full_item=infinity_service::items::load_items(&r.db,&r.sde,ItemQuery::Id(filled)).await.unwrap().pop().unwrap();
        assert!(items::quantities::apply(&r.db,&std::collections::BTreeMap::from([(filled,items::quantities::QuantityChange::new(&full_item,None))])).await.unwrap());
    }
    let cargo_state=|rows:Vec<items::loading::GameItem>|rows.into_iter().map(|row|
        (row.item_id,(row.type_id,row.owner_id,row.location_id,row.flag_id,row.quantity,row.singleton)))
        .collect::<std::collections::BTreeMap<_,_>>();
    let reserved_stock=skyhooks::stocks(&r.db,item).await.unwrap();
    let reserved_cargo=cargo_state(items::loading::load_items(&r.db,ItemQuery::LocationOwnerFlags(f.ids.ships[0],f.ids.characters[0],&[FLAG_CARGO])).await.unwrap());
    let reservation=r.world.reserve_structure_access(active.system_id,crate::space::access::Target::Skyhook(item),f.ids.characters[0],f.ids.ships[0],infinity_core::consts::DRONE_SCOOP_RANGE).await.unwrap();
    let command=crate::space::skyhooks::access_tests::navigation_prohibited(&r,&f.identity(0)).await;
    assert_eq!(skyhooks::stocks(&r.db,item).await.unwrap(),reserved_stock);
    assert_eq!(cargo_state(items::loading::load_items(&r.db,ItemQuery::LocationOwnerFlags(f.ids.ships[0],f.ids.characters[0],&[FLAG_CARGO])).await.unwrap()),reserved_cargo);
    drop(reservation);
    crate::space::skyhooks::access_tests::navigation_released(&r,&f.identity(0),command).await;
    let qty=service::storage::extract(r.clone(),f.identity(0),item,FLAG_CARGO,1).await.unwrap();assert_eq!(qty,1);
    let after=skyhooks::stocks(&r.db,item).await.unwrap();
    assert_eq!(after.iter().map(|s|s.secure).sum::<i64>()+qty,before.iter().map(|s|s.secure).sum::<i64>());
    assert_eq!(after.iter().map(|s|s.surplus).sum::<i64>(),before.iter().map(|s|s.surplus).sum::<i64>());
    let cargo=items::loading::load_items(&r.db,ItemQuery::LocationOwnerFlags(f.ids.ships[0],f.ids.characters[0],&[FLAG_CARGO])).await.unwrap();
    assert_eq!(cargo.iter().filter(|item|i64::from(item.type_id)==reagent.type_id).map(|item|item.quantity).sum::<i64>(),qty);
    super::skyhook_runtime::run(f,&r,item).await;
    // A real resource publication settles all old segments before emitting any
    // current-version projection; the later child resolves this durable head.
    let _resource_restore=skyhook_fixture::publish_definitions(f,&r,item).await;
    // Corporate transfer does not change the Hub claim or mint a fresh acquire fee.
    let harvest_before_transfer=service::queries::local_harvest(&r.db,active.system_id,&definitions).await.unwrap();
    skyhook_fixture::transfer_to_restart_owner(f,&r,item).await;
    assert_eq!(service::queries::local_harvest(&r.db,active.system_id,&definitions).await.unwrap(),harvest_before_transfer);
    assert_eq!(skyhooks::read(&r.db,item).await.unwrap().unwrap().corporation_id,f.ids.corps[1]);
    assert_eq!(infinity_storage::dao::sovereignty::systems::read(&r.db,f.ids.systems[0]).await.unwrap().unwrap().claim_corporation_id,Some(f.ids.corps[0]));
    // Destroy is a separate free RPC, not the second half of acquisition.
    let destroyed=capacity_item;
    let before_destroy=wallets::corporations::balance(&r.db,f.ids.corps[0],ACCOUNT_CASH).await.unwrap();
    assert_eq!(service::ownership::destroy(r.clone(),f.identity(0),vec![destroyed]).await.unwrap(),vec![destroyed]);
    assert!(skyhooks::read(&r.db,destroyed).await.unwrap().is_none());
    assert_eq!(wallets::corporations::balance(&r.db,f.ids.corps[0],ACCOUNT_CASH).await.unwrap(),before_destroy);
    // Actual alliance departure reaches the prepared Hub ownership boundary;
    // skyhook independent corporation and stock remain present in the same commit.
    let now=filetime_now();
    let prepared=crate::services::sovereignty::governance::prepare(&r.db,f.ids.corps[0],now).await.unwrap();
    let _market=infinity_economy::market::lock().await;
    let admitted=std::sync::Arc::new(crate::services::sovereignty::governance::admit(&r.world,prepared,Some(f.ids.characters[0])).unwrap());
    let alliance_policy=crate::services::alliances::policy::prepare().unwrap();
    let rules=*crate::services::alliances::policy::rules(&alliance_policy).unwrap();
    let receipt=crate::services::crimewatch::law::acknowledge(&r.world,crate::space::targeting::next_generation(),&crate::space::combat::law::LawScope {characters:Vec::new(),corporations:vec![f.ids.corps[0]],alliances:vec![f.ids.alliances[0]],war_owners:vec![f.ids.corps[0],f.ids.alliances[0]]}).await.unwrap();
    let attempt=receipt.attempt();let world=r.world.clone();
    r.db.transaction(|tx,outbox:&mut Outbox| {let admitted=admitted.clone();let attempt=attempt.clone();outbox.law_attempt(attempt.clone());Box::pin(async move {
        infinity_social::alliances::alliance_registry::delete_member(tx,outbox,Some((ids.characters[0],ids.corps[0])),ids.alliances[0],ids.corps[0],now,&admitted,&rules,false,crate::services::sovereignty::stale_error,||attempt.mark_written()).await.map(|_|())
    })},|value,outbox|async move {dispatch_world(value,outbox,&world)}).await.unwrap();
    assert!(receipt.prove(&r.db,&r.world).await);
    drop(_market);
    assert_eq!(skyhooks::read(&r.db,item).await.unwrap().unwrap().corporation_id,f.ids.corps[1]);
    assert!(service::ownership::destroy(r.clone(),f.identity(0),vec![item]).await.is_err());
    r.world.flush_positions().await.unwrap();
}
