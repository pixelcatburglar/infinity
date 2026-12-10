//! Lawful already-claimed Hub snapshots and real gate topology for workforce flows.
//! Uses the existing integration identity/cleanup and retained sovereignty policy.
//! No capture clocks, deadlines or production rows are subsequently edited by tests.
use std::collections::{BTreeMap,BTreeSet,VecDeque};
use infinity_core::{consts::{GROUP_SUN,KNOWN_SPACE_SYSTEM_START,WORMHOLE_SYSTEM_START},time::filetime_now};
use infinity_storage::dao::{items,sovereignty::{capture,history,policy as policies,structures,systems}};
use super::super::fixture::{Fixture,star_position};

fn eligible(sde:&infinity_sde::Sde,system:i64)->bool {
    sde.map.system(system).is_some_and(|row| (KNOWN_SPACE_SYSTEM_START..WORMHOLE_SYSTEM_START).contains(&system)
        && row.faction_id.is_none() && row.security.is_some_and(|v|v.is_finite() && v<=0.0 && v<=sde.sovereignty.hub().deploy.max_security_level)
        && row.constellation_id.is_some() && row.region_id.is_some())
        && sde.map.celestials(system).filter(|c|c.group_id==Some(i64::from(GROUP_SUN)) && [c.x,c.y,c.z].iter().all(|v|v.is_some_and(f64::is_finite))).count()==1
}
pub(super) fn capacity(sde:&infinity_sde::Sde,system:i64)->bool {
    sde.sov_resources.planets.iter().any(|p|p.workforce>0 && p.reagents.is_empty()
        && sde.map.celestial(p.planet).is_some_and(|c|c.solar_system_id==Some(system)))
}
/// ponytail: 32 systems bound this fixture's search/evidence, not gameplay.
/// If real topology needs more, grow the shared Copy identity arrays together.
pub(crate) fn topology(sde:&infinity_sde::Sde)->Vec<i64> {
    let candidates:BTreeSet<_>=sde.map.systems().map(|s|s.solar_system_id).filter(|&s|eligible(sde,s)).collect();
    for &root in &candidates {
        let mut parent=BTreeMap::from([(root,root)]);
        let mut queue=VecDeque::from([root]);
        while let Some(system)=queue.pop_front() {
            for &next in sde.map.jumps(system) {
                if parent.len()==32 {break;}
                if candidates.contains(&next) && !parent.contains_key(&next) {parent.insert(next,system);queue.push_back(next);}
            }
        }
        let branches:BTreeSet<_>=parent.iter().filter_map(|(&s,&p)|(s!=root).then_some(p)).collect();
        let leaves:Vec<_>=parent.keys().copied().filter(|s|!branches.contains(s) && capacity(sde,*s)).collect();
        if leaves.len()<4 {continue;}
        let Some(&distant)=leaves.iter().find(|&&s|!sde.map.jumps(root).contains(&s)) else {continue;};
        let sources:Vec<_>=std::iter::once(distant).chain(leaves.into_iter().filter(|s|*s!=distant)).take(4).collect();
        let mut needed=BTreeSet::from([root]);
        for source in &sources {let mut at=*source;while at!=root {needed.insert(at);at=parent[&at];}}
        // Destination first, then four distinct sources, then their real transit Hubs.
        let mut result=vec![root];result.extend(&sources);
        result.extend(needed.into_iter().filter(|s|*s!=root && !sources.contains(s)));
        assert!(result.len()>=6 && result.len()<=32);
        return result;
    }
    panic!("real eligible gate topology needs four workforce leaves and a non-adjacent source within the fixture bound");
}
/// Initial state after completed legal claims: item owner, claim/epoch, target,
/// retained policy and immutable history describe the same world.
pub(in crate::services::sovereignty::tests::integration) async fn claimed(f:&Fixture,network:&[i64])->Vec<(i64,i64)> {
    claimed_at(f,network,filetime_now()).await
}
/// Create a complete pre-existing legal claim once, before the scene operates.
pub(in crate::services::sovereignty::tests::integration) async fn claimed_at(f:&Fixture,network:&[i64],now:i64)->Vec<(i64,i64)> {
    let pin=crate::lua::content_policy("sovereignty").unwrap();
    let checkpoint=i64::try_from(pin.checkpoint_interval_ms().unwrap()).unwrap();
    let namespace=pin.namespace().to_owned();let version=pin.version().to_owned();
    let ids=f.ids;let sde=f.resources.sde.clone();let network=network.to_vec();
    let hubs=f.resources.db.transaction(|tx,_:&mut ()| {
        let (network,sde,namespace,version)=(network.clone(),sde.clone(),namespace.clone(),version.clone());
        Box::pin(async move {
            policies::lock(tx,ids.alliances[0]).await?;
            let mut hubs=Vec::new();
            for system in network {
                let previous=systems::lock(tx,system).await?;assert!(previous.hub_item_id.is_none());
                let item=items::creation::positioned(tx,sde.sovereignty.hub().type_id,ids.corps[0],system,star_position(&sde,system)).await?;
                let epoch=previous.ownership_epoch+1;
                let updated=systems::replace(tx,&previous,&systems::SystemChange {hub_item_id:Some(item),claim_corporation_id:Some(ids.corps[0]),alliance_id:Some(ids.alliances[0]),claim_time:Some(now),ownership_epoch:epoch}).await?.unwrap();
                assert!(structures::insert(tx,&structures::StructureRow {item_id:item,system_id:system,source_item_id:item,deployer_character_id:ids.characters[0],deployer_corporation_id:ids.corps[0],deployed_at:now,content_namespace:namespace.clone(),content_version:version.clone(),self_destruct_due_at:None,self_destruct_actor:None}).await?);
                let def=&sde.sovereignty.hub().capture;
                assert!(capture::insert(tx,&capture::CaptureRow {target_item_id:item,system_id:system,ownership_epoch:epoch,controlling_team:Some(ids.alliances[0]),scoring_team:None,defender_team:ids.alliances[0],score:1.0,rate:0.0,blocked:false,score_sim_time:now,checkpoint_wall_time:now,revision:0,capture_time_seconds:def.capture_time_seconds,defensive_regen_rate:def.defensive_regen_rate,checkpoint_interval_ms:checkpoint,content_namespace:namespace.clone(),content_version:version.clone()}).await?);
                assert!(history::insert(tx,&history::HistoryRow {history_id:0,system_id:system,hub_item_id:item,old_corporation_id:None,new_corporation_id:Some(ids.corps[0]),old_alliance_id:None,new_alliance_id:Some(ids.alliances[0]),old_epoch:previous.ownership_epoch,new_epoch:updated.ownership_epoch,reason:crate::services::sovereignty::TransitionKind::Claimed.as_str().into(),at:now,actor_id:Some(ids.characters[0]),operation_key:format!("fixture-claim:{item}"),content_namespace:namespace.clone(),content_version:version.clone()}).await?.is_some());
                hubs.push((item,system));
            }
            Ok::<_,infinity_storage::Error>(hubs)
        })
    },|hubs,()|async move {Ok(hubs)}).await.unwrap();
    let expected=policies::read(&f.resources.db,ids.alliances[0]).await.unwrap().unwrap();
    let owned=systems::for_alliance(&f.resources.db,ids.alliances[0]).await.unwrap();
    let plan=crate::services::sovereignty::policy::prepare_initial(&pin,&expected,&owned,hubs[0].1,now).unwrap();
    let plan=std::sync::Arc::new(plan);
    f.resources.db.transaction(|tx,_:&mut ()| {let (expected,plan)=(expected.clone(),plan.clone());Box::pin(async move {
        let locked=policies::lock(tx,ids.alliances[0]).await.map_err(infinity_service::call::db_err)?;assert_eq!(locked,expected);
        crate::services::sovereignty::policy::apply(tx,&expected,&plan,now).await?;
        Ok::<_,infinity_service::call::CallError>(())
    })},|(),()|async {Ok(())}).await.unwrap();
    crate::services::sovereignty::recovery::recover(&f.resources).await.unwrap();
    crate::space::sovereignty::open(&f.resources.world);
    hubs
}
