//! Dedicated-database campaign player flows using the shared real SDE/ship assembly fixture.
//! Long calendar deadlines enter the production kernel with a captured time; endpoint
//! observations are trusted actor boundary facts, not substitutes for the native Entosis test.
use std::time::Duration;
use infinity_core::time::filetime_now;
use infinity_core::consts::sovereignty::ATTACKING_TEAM;
use infinity_storage::dao::sovereignty::{campaigns as dao,capture,nodes,structures,systems,sources,windows};
use crate::services::sovereignty::{self,campaigns,deploy::{self,DeployRequest},lifecycle::{self,CaptureOutcome},CaptureObservation,CaptureContributor,CaptureContribution};
use marshal::Value;
use super::{fixture::Fixture,native,scenarios};

async fn proof(f:&Fixture,mut target:capture::CaptureRow,source_revision:i64,pilot:usize,not_before:i64)->CaptureObservation {
    let location=infinity_storage::dao::characters::ship::current(&f.resources.db,f.ids.characters[pilot]).await.unwrap().expect("current endpoint pilot");
    assert_eq!(location.system,Some(target.system_id));
    assert_eq!(location.ship,Some(f.ids.ships[pilot]));
    assert!(location.station.is_none());
    let alliance=location.alliance.expect("current endpoint alliance");
    let team=if alliance==target.defender_team {alliance}else {ATTACKING_TEAM};
    target.controlling_team=Some(team);target.scoring_team=Some(team);target.score=1.0;target.rate=1.0;target.blocked=false;
    let revision=sources::versions(&f.resources.db,&[f.ids.characters[pilot]]).await.unwrap().remove(0).revision;
    // An endpoint belongs to the current source generation, not the anchor's older clock.
    let endpoint_at=filetime_now().max(not_before).max(target.score_sim_time);
    target.score_sim_time=endpoint_at;
    target.checkpoint_wall_time=endpoint_at;
    let contributor=CaptureContributor {character_id:f.ids.characters[pilot],ship_id:location.ship.unwrap(),module_id:f.ids.modules[pilot],corporation_id:location.corporation,alliance_id:alliance,source_revision:revision};
    CaptureObservation {contributors:vec![CaptureContribution {contributor:contributor.clone(),through:target.score_sim_time}],claimant:Some(contributor),target,system_revision:source_revision}
}

/// Only the two trusted service-boundary scenarios use this bounded reprepare.
/// The native scenario obtains its frozen observation from the real actor worker.
async fn settle_boundary(f:&Fixture,pilot:usize,mut observation:CaptureObservation,calendar:Option<i64>)->CaptureOutcome {
    tokio::time::timeout(Duration::from_secs(20),async {
        let identity=(observation.target.target_item_id,observation.target.system_id,observation.target.ownership_epoch);
        let source=match nodes::read(&f.resources.db,identity.0).await.unwrap() {
            Some(node)=>{
                assert!(calendar.is_none(),"a node is not a reinforcement Hub");
                let row=dao::read(&f.resources.db,node.campaign_id).await.unwrap().unwrap();
                (row.source_system_id,row.source_item_id,Some(row.campaign_id))
            },
            None if calendar.is_none()=>return lifecycle::claim(f.resources.clone(),observation).await.unwrap(),
            None=>(identity.1,identity.0,None),
        };
        for _ in 0..4 {
            let outcome=if calendar.is_some() {
                campaigns::reinforce_at(f.resources.clone(),observation.clone(),observation.target.score_sim_time).await.unwrap()
            } else {
                lifecycle::claim(f.resources.clone(),observation.clone()).await.unwrap()
            };
            let (anchor,revision)=match outcome {
                CaptureOutcome::Claimed=>return CaptureOutcome::Claimed,
                CaptureOutcome::Rejected {current,changes}=>{
                    assert!(calendar.is_some() && changes.is_empty() && current.system.system_id==source.0
                        && current.system.hub_item_id==Some(source.1) && current.system.ownership_epoch==identity.2
                        && current.hub.as_ref().is_some_and(|hub|hub.structure.item_id==identity.0),
                        "non-repreparable Hub rejection: observation={observation:?}, current={current:?}, changes={changes:?}");
                    let anchor=current.capture.as_ref().expect("rejected Hub anchor");
                    assert_eq!((anchor.target_item_id,anchor.system_id,anchor.ownership_epoch),identity,"Hub identity changed: {current:?}");
                    assert!(anchor.revision>observation.target.revision,"Hub rejection did not advance CAS: observation={observation:?}, current={current:?}");
                    (anchor.clone(),current.system.revision)
                },
                CaptureOutcome::NodeRejected {node:Some(node),changes}=>{
                    assert!(calendar.is_none() && changes.is_empty() && node.campaign.source_system_id==source.0
                        && node.campaign.source_item_id==source.1 && Some(node.campaign.campaign_id)==source.2
                        && node.campaign.ownership_epoch==identity.2 && node.node.item_id==identity.0 && node.node.system_id==identity.1,
                        "non-repreparable node rejection: observation={observation:?}, node={node:?}, changes={changes:?}");
                    assert_eq!((node.capture.target_item_id,node.capture.system_id,node.capture.ownership_epoch),identity,"node identity changed: {node:?}");
                    assert!(node.capture.revision>observation.target.revision,"node rejection did not advance CAS: observation={observation:?}, node={node:?}");
                    (node.capture,node.campaign.source_revision)
                },
                CaptureOutcome::NodeRejected {node:None,changes}=>{
                    assert!(changes.is_empty(),"removed node has source changes: observation={observation:?}, changes={changes:?}");
                    return CaptureOutcome::NodeRejected {node:None,changes};
                },
            };
            observation=proof(f,anchor,revision,pilot,calendar.unwrap_or_else(filetime_now)).await;
        }
        panic!("trusted endpoint exhausted four strictly advancing CAS preparations: {observation:?}");
    }).await.expect("trusted endpoint exceeded its bounded preparation deadline")
}

pub(super) async fn start(f:&Fixture,index:usize)->dao::CampaignRow {
    let r=&f.resources;
    let hub=deploy::deploy(r.clone(),f.identity(index),DeployRequest {source_item_id:f.ids.sources[index],quantity:1,whose_behalf:None}).await.unwrap().item_id;
    scenarios::claim_for(f,hub,index).await;
    sovereignty::windows::freeze(r,f.ids.alliances[0],filetime_now()).await.unwrap();
    let system=systems::read(&r.db,f.ids.systems[index]).await.unwrap().unwrap();
    let window=windows::read(&r.db,system.system_id,system.ownership_epoch,filetime_now()).await.unwrap().remove(0);
    let hub_row=structures::snapshots(&r.db,Some(system.system_id),None).await.unwrap().remove(0);
    f.install_pilot_in_system(2,system.system_id,[hub_row.x.unwrap(),hub_row.y.unwrap(),hub_row.z.unwrap()]).await;
    let target=capture::read(&r.db,hub).await.unwrap().unwrap();
    let observation=proof(f,target,system.revision,2,window.starts_at).await;
    let at=observation.target.score_sim_time;
    assert!(at<window.ends_at);
    assert!(matches!(settle_boundary(f,2,observation,Some(at)).await,CaptureOutcome::Claimed));
    let reinforced=dao::for_hub(&r.db,hub).await.unwrap().unwrap();
    assert_eq!(reinforced.adm,window.adm);
    assert_eq!(systems::read(&r.db,system.system_id).await.unwrap().unwrap(),system,"first enemy endpoint retains owner and claim epoch");
    campaigns::advance(r,reinforced.campaign_id,reinforced.starts_at).await.unwrap();
    let row=dao::read(&r.db,reinforced.campaign_id).await.unwrap().unwrap();
    assert_eq!(nodes::list(&r.db,Some(row.campaign_id),None).await.unwrap().len(),4);
    sovereignty::recovery::recover(r).await.unwrap();crate::space::sovereignty::open(&r.world);
    dao::read(&r.db,row.campaign_id).await.unwrap().unwrap()
}

async fn endpoint(f:&Fixture,node:&nodes::NodeRow,pilot:usize)->CaptureObservation {
    f.install_pilot_in_system(pilot,node.system_id,[node.x,node.y,node.z]).await;
    let row=dao::read(&f.resources.db,node.campaign_id).await.unwrap().unwrap();
    proof(f,capture::read(&f.resources.db,node.item_id).await.unwrap().unwrap(),row.source_revision,pilot,filetime_now()).await
}
async fn finish_nodes(f:&Fixture,campaign:i64,pilot:usize,count:usize) {
    for _ in 0..count {
        let node=nodes::list(&f.resources.db,Some(campaign),None).await.unwrap().remove(0);
        let observation=endpoint(f,&node,pilot).await;
        assert!(matches!(settle_boundary(f,pilot,observation.clone(),None).await,CaptureOutcome::Claimed));
        assert!(matches!(lifecycle::claim(f.resources.clone(),observation).await.unwrap(),CaptureOutcome::NodeRejected{node:None,..}),"a consumed real item cannot score twice");
    }
}
fn facts(f:&Fixture,row:&dao::CampaignRow)->serde_json::Value {
    serde_json::json!({"source_system":row.source_system_id,"source_item":row.source_item_id,"event_type":row.event_type,"defender":row.defender_id,"starts_at":row.starts_at,"adm":row.adm,"score":row.defender_score,"hub_type":f.resources.sde.sovereignty.hub().type_id})
}
fn record(f:&Fixture,id:&str,method:&str,value:&Value,facts:serde_json::Value) {
    super::capture::record("INFINITY_SOV_CAMPAIGN_CAPTURE_DIR",id,value,serde_json::json!({"test":"reinforcement_campaign_attacker_and_defender_player_flow","service":"allianceRegistry","method":method,"session":{"charid":f.ids.characters[0],"corpid":f.ids.corps[0],"allianceid":f.ids.alliances[0]},"facts":facts}));
}

pub(super) async fn outcomes(f:&Fixture) {
    let r=&f.resources;
    let (mut client,_peer)=native::client(f,0,f.ids.systems[0]).await;
    let (notice_tx,mut notices)=tokio::sync::mpsc::unbounded_channel();r.world.register_pilot(f.ids.characters[0],notice_tx);
    let attack=start(f,0).await;
    let defense=start(f,1).await;
    let binding=Value::tuple([Value::Int(f.ids.alliances[0]),Value::Int(1)]);
    let value=native::call(&mut client,"allianceRegistry","GetAllianceSovereigntyStructuresInfo",&[],true,Some(&binding),&Value::Dict(vec![])).await.unwrap();
    record(f,"campaign-active","GetAllianceSovereigntyStructuresInfo",&value,facts(f,&attack));
    let node=nodes::list(&r.db,Some(attack.campaign_id),None).await.unwrap().remove(0);
    f.install_pilot_in_system(0,node.system_id,[node.x,node.y,node.z]).await;
    let (destiny_tx,mut destiny_rx)=tokio::sync::mpsc::unbounded_channel();
    r.world.observe(node.system_id,f.ids.characters[0],f.ids.ships[0],destiny_tx).await.unwrap();
    let crate::space::SceneDelivery::Destiny(batch)=destiny_rx.recv().await.expect("initial scene delivery") else { panic!("initial Destiny batch") };
    let slim=batch.payloads(false).find_map(|encoded| {
        let payload=marshal::loads(encoded.as_bytes().unwrap()).unwrap();
        native::node_slim(&payload,node.item_id).cloned()
    }).expect("initial scene contains SetState");
    r.world.unobserve(f.ids.characters[0]);
    record(f,"command-node","CommandNodeSlim",&slim,facts(f,&attack));
    let before=nodes::list(&r.db,Some(attack.campaign_id),None).await.unwrap();
    sovereignty::recovery::recover(r).await.unwrap();crate::space::sovereignty::open(&r.world);
    assert_eq!(nodes::list(&r.db,Some(attack.campaign_id),None).await.unwrap(),before,"restart retains item IDs and positions");
    finish_nodes(f,attack.campaign_id,2,7).await;
    assert_eq!(dao::read(&r.db,attack.campaign_id).await.unwrap().unwrap().defender_score,11);
    finish_nodes(f,attack.campaign_id,2,2).await;
    let resolved=dao::read(&r.db,attack.campaign_id).await.unwrap().unwrap();
    assert_eq!((resolved.state,resolved.defender_score),(3,0));
    let source=systems::read(&r.db,attack.source_system_id).await.unwrap().unwrap();assert!(source.hub_item_id.is_none() && source.alliance_id.is_none());
    assert!(nodes::list(&r.db,Some(attack.campaign_id),None).await.unwrap().is_empty());
    assert_eq!(dao::read(&r.db,defense.campaign_id).await.unwrap().unwrap().defender_score,60,"campaign scores never leak");
    finish_nodes(f,defense.campaign_id,1,4).await;
    // Different current pilots complete two real nodes concurrently at the terminal score.
    let pair=nodes::list(&r.db,Some(defense.campaign_id),None).await.unwrap();
    let first=endpoint(f,&pair[0],0).await;
    let second=endpoint(f,&pair[1],1).await;
    let (a,b)=tokio::join!(settle_boundary(f,0,first,None),settle_boundary(f,1,second,None));
    assert!(matches!(a,CaptureOutcome::Claimed));assert!(matches!(b,CaptureOutcome::Claimed));
    let defended=dao::read(&r.db,defense.campaign_id).await.unwrap().unwrap();assert_eq!((defended.state,defended.defender_score),(2,100));
    assert_eq!(systems::read(&r.db,defense.source_system_id).await.unwrap().unwrap().hub_item_id,Some(defense.source_item_id));
    assert!(nodes::list(&r.db,Some(defense.campaign_id),None).await.unwrap().is_empty());
    sovereignty::recovery::recover(r).await.unwrap();crate::space::sovereignty::open(&r.world);
    assert!(nodes::list(&r.db,None,None).await.unwrap().is_empty());
    for kind in [160,161,162] {
        let (_,args)=std::iter::from_fn(||notices.try_recv().ok()).find(|(name,args)|name=="OnNotificationReceived" && args.get(1)==Some(&Value::Int(kind))).unwrap();
        let mut metadata=facts(f,&attack);metadata["type"]=kind.into();metadata["constellation"]=attack.constellation_id.into();
        record(f,&format!("notice-{kind}"),"OnNotificationReceived",&Value::Tuple(args),metadata);
    }
}

pub(super) async fn source_changes(f:&Fixture) {
    let r=&f.resources;let original=start(f,0).await;
    let pin=crate::lua::retained_content(&original.content_namespace,&original.content_version).unwrap();
    let rules=pin.campaign().unwrap();
    let before=nodes::list(&r.db,Some(original.campaign_id),None).await.unwrap().len();
    campaigns::advance(r,original.campaign_id,original.next_spawn_at+rules.growth_ticks*100).await.unwrap();
    let grown=nodes::list(&r.db,Some(original.campaign_id),None).await.unwrap();
    assert!(grown.len()>=before && grown.len()<=before+1,"missed growth intervals are not played offline");
    assert!(grown.len() as i64<=rules.total_limit);
    for node in &grown {assert!(grown.iter().filter(|other|other.system_id==node.system_id).count() as i64<=rules.per_system_limit);}
    let hub=structures::snapshots(&r.db,Some(original.source_system_id),None).await.unwrap().remove(0);
    f.install_pilot_in_system(0,original.source_system_id,[hub.x.unwrap(),hub.y.unwrap(),hub.z.unwrap()]).await;
    let upgrade_assets=super::upgrade_terminal::install(f,&hub).await;
    lifecycle::transfer(r.clone(),f.identity(0),original.source_item_id,f.ids.corps[0],f.ids.corps[1]).await.unwrap();
    let transferred=dao::for_hub(&r.db,original.source_item_id).await.unwrap().unwrap();
    assert_eq!((transferred.starts_at,transferred.adm,transferred.ownership_epoch,transferred.content_version.as_str()),(original.starts_at,original.adm,original.ownership_epoch,original.content_version.as_str()));
    super::upgrade_terminal::transferred(f,&upgrade_assets).await;
    f.install_pilot_in_system(1,original.source_system_id,[hub.x.unwrap(),hub.y.unwrap(),hub.z.unwrap()]).await;
    lifecycle::destruct(r.clone(),f.identity(1),original.source_item_id,true).await.unwrap();
    let pending=structures::read(&r.db,original.source_item_id).await.unwrap().unwrap();
    let system=systems::read(&r.db,original.source_system_id).await.unwrap().unwrap();
    let payload=sovereignty::jobs::DestructPayload {item:original.source_item_id,system:system.system_id,ownership_epoch:system.ownership_epoch,system_revision:system.revision,due:pending.self_destruct_due_at.unwrap()};
    lifecycle::finish_destruct_at(r.clone(),payload.clone(),payload.due).await.unwrap();
    let surviving=super::upgrade_terminal::destroyed(f,&upgrade_assets).await;
    lifecycle::finish_destruct_at(r.clone(),payload.clone(),payload.due).await.unwrap();
    assert_eq!(super::upgrade_terminal::destroyed(f,&upgrade_assets).await,surviving,"stale Hub terminal cannot reroll or duplicate surviving assets");
    assert_eq!(dao::read(&r.db,original.campaign_id).await.unwrap().unwrap().state,4);
    assert!(nodes::list(&r.db,Some(original.campaign_id),None).await.unwrap().is_empty());
    assert!(systems::read(&r.db,system.system_id).await.unwrap().unwrap().hub_item_id.is_none());
    sovereignty::recovery::recover(r).await.unwrap();crate::space::sovereignty::open(&r.world);
    assert!(nodes::list(&r.db,None,None).await.unwrap().is_empty());
}
