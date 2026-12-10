//! One real scene family regression for retained first-success and keyed completion.
use super::*;
use crate::services::exploration::{landing::tests as landing, dungeons};
use crate::lua::content::exploration_dungeons as model;

async fn probe(db:&Db,site:i64)->(Vec<i64>,Vec<i64>,bool,Vec<i64>) {
    let row=db.query_one("SELECT mandatory_containers,hacked,completed_at IS NOT NULL AS completed,successful_participants FROM game.exploration_sites WHERE site_id=$1",&[&site]).await.unwrap();
    (row.get("mandatory_containers"),row.get("hacked"),row.get("completed"),row.get("successful_participants"))
}

#[tokio::test]
#[ignore="real retained mod and dedicated SDE database; run this exact test in its own process"]
async fn retained_any_and_required_keys_complete_once_from_real_hacks() {
    let (mut f,root)=landing::fixture().await;
    let baseline=system_sites(f.system).into_iter().map(|site|site.id).collect();
    let (other,_)=f.add_pilot().await;
    let result=crate::tests::catch_scenario(async {
        let pin=crate::lua::content_policy(model::NAMESPACE).unwrap();
        let layouts=pin.exploration_dungeons().unwrap();
        for keyed in [false,true] {
            let layout=layouts.sites.values().find(|layout| {
                let containers=layout.rooms.iter().flat_map(|room|&room.objects)
                    .filter(|object|object.role==model::ObjectRole::Container).count();
                layout.completion==model::Completion::Containers && match &layout.container_policy {
                    model::ContainerPolicy::Any=>!keyed && containers>1,
                    model::ContainerPolicy::ObjectKeys {object_ids}=>keyed && !object_ids.is_empty() && object_ids.len()<containers,
                    _=>false,
                }
            }).expect("retained layout must distinguish subset completion from all-container completion");
            let native=f.sde.dungeons.get(layout.id).unwrap();
            let id=infinity_storage::dao::exploration::next_site_id(&f.db).await.unwrap();
            let mut site=new_site(id,f.system,exploration_site_position(&f.sde,f.system),Kind::Signature,
                if native.archetype==Some(ARCHETYPE_RELIC) {STRENGTH_MAGNETOMETRIC}else{STRENGTH_RADAR},
                1.0,&mut system_sites(f.system).into_iter().map(|site|site.target).collect());
            site.dungeon_id=Some(native.id);site.name_id=native.name_id;
            site.archetype=native.archetype;
            site.difficulty=native.difficulty.unwrap_or(1);site.faction=native.faction_id;
            dungeons::bind_new(&mut site).unwrap();
            save_site(&f.db,&site).await.unwrap();
            state().sites.insert(site.id,site.clone());
            dungeons::install_regions(&f.world,&site).await.unwrap();
            tokio::time::timeout(Duration::from_secs(30),dungeons::arrive(&f.db,&f.world,site.id,None)).await.unwrap().unwrap();
            let current=state().sites[&site.id].clone();
            let cans=current.containers.clone().unwrap();
            let original=probe(&f.db,site.id).await;
            assert_eq!(original.0,cans);assert!(original.1.is_empty() && !original.2 && original.3.is_empty());
            let required=match &layout.container_policy {
                model::ContainerPolicy::Any=>vec![cans[0]],
                model::ContainerPolicy::ObjectKeys {object_ids}=>layout.rooms.iter().flat_map(|room|&room.objects)
                    .filter(|object|object.role==model::ObjectRole::Container).zip(&cans)
                    .filter_map(|(object,can)|object_ids.contains(&object.id).then_some(*can)).collect(),
                _=>unreachable!(),
            };
            let optional=if keyed {Some(*cans.iter().find(|id|!required.contains(id)).expect("real keyed layout has a non-required can"))}else{None};
            let context=FactContext {corporation_id:None,alliance_id:None,faction_id:None,ship_id:None,
                ship_type_id:None,system_id:Some(f.system),station_id:None,origin:FactOrigin::Natural};
            if let Some(can)=optional {
                super::super::super::container_hacked(&f.db,&f.world,can,f.owner,context.clone()).await.unwrap();
                assert!(!probe(&f.db,site.id).await.2);
                assert!(landing::site_completions(&f.db,site.id).await.is_empty(),"optional success is participation, not a keyed terminal");
            }
            let winner=if keyed {other}else{f.owner};
            for &can in &required {
                super::super::super::container_hacked(&f.db,&f.world,can,winner,context.clone()).await.unwrap();
            }
            super::super::super::container_hacked(&f.db,&f.world,required[0],other,context).await.unwrap();
            let after=probe(&f.db,site.id).await;
            assert_eq!(after.0,original.0,"the full original mandatory membership never shrinks to the successful subset");
            assert!(after.2);
            let mut expected=if keyed {vec![f.owner,other]}else{vec![f.owner]};expected.sort_unstable();
            assert_eq!(after.3,expected);
            let events=landing::site_completions(&f.db,site.id).await;
            assert_eq!(events.len(),1,"subset completion and replay share one durable terminal");
            assert!(matches!(&events[0],crate::lua::events::GameEvent::ExplorationSiteCompleted {participants,..} if participants==&expected));
            eprintln!("retained container terminal: site={} system={} dungeon={} version={:?} keyed={} original={:?} hacked={:?} participants={:?}",
                site.id,site.system,layout.id,site.content_version,keyed,after.0,after.1,after.3);
        }
    }).await;
    landing::cleanup(&f,f.system,&baseline).await;
    f.cleanup().await;
    std::fs::remove_dir_all(root).unwrap();
    result.unwrap();
}
