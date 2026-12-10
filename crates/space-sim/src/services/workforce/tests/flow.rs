//! Real workforce gateway player flow, sharing the sovereignty fixture and cleanup.
//! Exercises the original workforce messenger/controller contract over real gates,
//! Hub/skyhook authority and the committed resource projection; no timer shortcuts.
#[path="fixture.rs"]
pub(super) mod scene;
#[path="restart.rs"]
mod restart;
use std::sync::Arc;
use prost::Message;
use prost_reflect::DynamicMessage;
use crate::{gateway::{self,message,workforce::{self as wire_api,tests::Capture}},services::{workforce::{self,Resources,model::{Configuration,State}},skyhooks}};
use super::{fixture::{Fixture,Ids},skyhook_fixture};

fn message_child(message:&DynamicMessage,field:&str)->DynamicMessage {
    message.get_field_by_name(field).unwrap().as_message().unwrap().clone()
}
fn resources(f:&Fixture)->Resources {Resources {db:f.resources.db.clone(),sde:f.resources.sde.clone(),world:f.resources.world.clone()}}
fn request(name:&str,hub:i64)->DynamicMessage {
    let mut request=message::named(name).unwrap();message::sequential(&mut request,"hub",u64::try_from(hub).unwrap()).unwrap();request
}
async fn configure(f:&Fixture,gateway:&gateway::Gateway,capture:&mut Capture,hub:i64,configuration:Configuration,pilot:usize,stage:&str,status:u32) {
    let mut configuration=configuration;
    if let Configuration::Import { sources }=&mut configuration { sources.sort_unstable(); }
    let mut req=request(wire_api::CONFIGURE,hub);
    message::nested(&mut req,"configuration",wire_api::wire::configuration(&configuration).unwrap()).unwrap();
    capture.send(gateway,req,f.ids.account,f.ids.characters[pilot],stage,hub,status).await;
}
async fn observe(f:&Fixture,gateway:&gateway::Gateway,capture:&mut Capture,hubs:&[(i64,i64)],stage:&str)->Vec<(Configuration,State)> {
    let mut rows=Vec::new();
    for &(hub,_) in hubs {
        let configuration=workforce::get_configuration(resources(f),f.identity(0),hub).await.unwrap();
        let state=workforce::get_state(resources(f),f.identity(0),hub).await.unwrap();
        let response=capture.send(gateway,request(wire_api::GET_CONFIGURATION,hub),f.ids.account,f.ids.characters[0],stage,hub,200).await.unwrap();
        assert_eq!(message_child(&response,"configuration").encode_to_vec(),wire_api::wire::configuration(&configuration).unwrap().encode_to_vec());
        let response=capture.send(gateway,request(wire_api::GET_STATE,hub),f.ids.account,f.ids.characters[0],stage,hub,200).await.unwrap();
        assert_eq!(message_child(&response,"state").encode_to_vec(),wire_api::wire::state(&state).unwrap().encode_to_vec());
        capture.send(gateway,request(wire_api::GET_HUBS,hub),f.ids.account,f.ids.characters[0],stage,hub,200).await.unwrap();
        rows.push((configuration,state));
    }
    rows
}
async fn budget(f:&Fixture,gateway:&gateway::Gateway,hubs:&[(i64,i64)])->Vec<(i64,i64,i64)> {
    let definitions=skyhooks::production::current().unwrap();let mut budgets=Vec::new();let mut connected=0;
    for &(hub,system) in hubs {
        let local=infinity_storage::dao::skyhooks::list(&f.resources.db,Some(system),None).await.unwrap().iter().filter(|r|r.active)
            .map(|r|definitions.resources.planets.iter().find(|p|p.planet==r.planet_id).unwrap().workforce).sum::<i64>();
        let state=workforce::get_state(resources(f),f.identity(0),hub).await.unwrap();
        let (imported,exported)=match state {State::Import {sources}=>(sources.iter().map(|(_,n)|n).sum(),0),State::Export {destination,amount}=>{if destination.is_some() {connected+=amount;}(0,amount)},_=>(0,0)};
        let response=gateway::sov_resources::tests::send(gateway,&request(gateway::sov_resources::HUB,hub),f.ids.account,f.ids.characters[0]).await;
        assert_eq!(response.status_code,200,"GetResources: {}",response.status_message);
        use prost_reflect::ReflectMessage;
        let response=DynamicMessage::decode(message::response_for(gateway::sov_resources::HUB).unwrap().descriptor(),response.payload.unwrap().value.as_slice()).unwrap();
        let workforce=message_child(&response,"workforce");
        assert_eq!(workforce.get_field_by_name("local_harvest").unwrap().as_u64(),Some(local as u64));
        assert_eq!(workforce.get_field_by_name("allocated").unwrap().as_u64(),Some(0));
        assert_eq!(workforce.get_field_by_name("available").unwrap().as_u64(),Some((local+imported-exported).max(0) as u64));
        let power=message_child(&response,"power");
        let expected_power=definitions.resources.stars.iter().filter(|p|f.resources.sde.map.celestial(p.star).is_some_and(|c|c.solar_system_id==Some(system))).map(|p|p.power).sum::<i64>()
            +infinity_storage::dao::skyhooks::list(&f.resources.db,Some(system),None).await.unwrap().iter().filter(|r|r.active).map(|r|definitions.resources.planets.iter().find(|p|p.planet==r.planet_id).unwrap().power).sum::<i64>();
        assert_eq!(power.get_field_by_name("local_harvest").unwrap().as_u64(),Some(expected_power as u64));
        assert_eq!(power.get_field_by_name("available").unwrap().as_u64(),Some(expected_power as u64));
        assert_eq!(power.get_field_by_name("allocated").unwrap().as_u64(),Some(0));
        budgets.push((local,imported,exported));
    }
    let imports:i64=budgets.iter().map(|r|r.1).sum();
    assert_eq!(imports,connected,"each connected source is credited exactly once");budgets
}
async fn orbital(gateway:&gateway::Gateway,f:&Fixture,item:i64,active:bool) {
    let name=if active {gateway::skyhooks::ACTIVATE}else{gateway::skyhooks::DEACTIVATE};
    let mut req=message::named(name).unwrap();message::sequential(&mut req,"skyhook",item as u64).unwrap();
    let result=gateway::sov_resources::tests::send(gateway,&req,f.ids.account,f.ids.characters[0]).await;
    assert_eq!(result.status_code,200,"{name}: {}",result.status_message);
}
pub(super) async fn run(f:&Fixture) {
    let network:Vec<_>=f.ids.network_systems.into_iter().filter(|s|*s!=0).collect();
    let hubs=scene::claimed(f,&network).await;
    assert!(!f.resources.sde.map.jumps(hubs[0].1).contains(&hubs[1].1),"the first source requires a genuine transit Hub");
    assert!(hubs.iter().all(|(hub,_)|*hub>i64::from(u32::MAX)));
    let mut orbitals=Vec::new();let mut capacities=Vec::new();
    for &(_,system) in &hubs[1..5] {
        let (_,item)=skyhook_fixture::capacity_ready(f,system).await;
        let row=infinity_storage::dao::skyhooks::read(&f.resources.db,item).await.unwrap().unwrap();
        assert!(row.active && row.silo_id.is_none());
        let capacity=skyhooks::production::current().unwrap().resources.planets.iter().find(|p|p.planet==row.planet_id).unwrap().workforce;
        assert!(capacity>0);orbitals.push(item);capacities.push(capacity);
    }
    skyhooks::recovery::restore(&f.resources.db,&f.resources.sde,&f.resources.world).await.unwrap();
    let _online=[skyhook_fixture::online(f,0),skyhook_fixture::online(f,1),skyhook_fixture::online(f,2)];
    let gateway=gateway::Gateway::new(f.resources.db.clone(),f.resources.world.clone(),Arc::new(infinity_config::Config::default()));
    let mut stream=gateway::tests::notice_stream(&f.resources.world,[9;16],f.ids.characters[0],4096);
    let mut capture=Capture::new();
    assert!(observe(f,&gateway,&mut capture,&hubs,"inactive").await.iter().all(|r|*r==(Configuration::Inactive,State::Inactive)));
    for &(hub,_) in &hubs[5..] {configure(f,&gateway,&mut capture,hub,Configuration::Transit,0,"transit",200).await;}
    observe(f,&gateway,&mut capture,&hubs,"transit").await;
    configure(f,&gateway,&mut capture,hubs[0].0,Configuration::Import {sources:vec![]},0,"import-empty",200).await;
    observe(f,&gateway,&mut capture,&hubs,"import-empty").await;
    for (index,&(hub,_)) in hubs[1..5].iter().enumerate() {
        configure(f,&gateway,&mut capture,hub,Configuration::Export {destination:None,amount:(capacities[index]/2).max(1)},0,"export-unassigned",200).await;
    }
    observe(f,&gateway,&mut capture,&hubs,"export-unassigned").await;
    configure(f,&gateway,&mut capture,hubs[0].0,Configuration::Import {sources:vec![hubs[1].1]},0,"connected-one",200).await;
    let one=observe(f,&gateway,&mut capture,&hubs,"connected-one").await;
    assert!(matches!(&one[1].1,State::Export {destination:Some(d),amount} if *d==hubs[0].1 && *amount>0));
    budget(f,&gateway,&hubs).await;
    // Only the edited source request moves its reciprocal membership: never a
    // second hand-written Configure for the old or new importing counterpart.
    configure(f,&gateway,&mut capture,hubs[4].0,Configuration::Import {sources:vec![]},0,"destination-edit",200).await;
    let first=Configuration::Export {destination:Some(hubs[0].1),amount:(capacities[0]/2).max(1)};
    let second=Configuration::Export {destination:Some(hubs[4].1),amount:(capacities[0]/2).max(1)};
    let (left,right)=tokio::join!(
        workforce::configure(resources(f),f.identity(0),hubs[1].0,first),
        workforce::configure(resources(f),f.identity(0),hubs[1].0,second));
    assert!(left.is_ok() || right.is_ok());
    let competed=observe(f,&gateway,&mut capture,&hubs,"competing-destinations").await;
    let Configuration::Export {destination:Some(winner),..}=&competed[1].0 else {panic!("one source must retain one destination");};
    for index in [0,4] {
        let Configuration::Import {sources}=&competed[index].0 else {panic!("destination must remain importing");};
        assert_eq!(sources.contains(&hubs[1].1),hubs[index].1==*winner);
    }
    budget(f,&gateway,&hubs).await;
    configure(f,&gateway,&mut capture,hubs[1].0,Configuration::Export {destination:Some(hubs[4].1),amount:(capacities[0]/2).max(1)},0,"destination-edit",200).await;
    let moved=observe(f,&gateway,&mut capture,&hubs,"destination-edit").await;
    assert_eq!(moved[0].0,Configuration::Import {sources:vec![]});
    assert_eq!(moved[4].0,Configuration::Import {sources:vec![hubs[1].1]});
    budget(f,&gateway,&hubs).await;
    configure(f,&gateway,&mut capture,hubs[4].0,Configuration::Export {destination:None,amount:(capacities[3]/2).max(1)},0,"three-sources",200).await;
    let sources:Vec<_>=hubs[1..4].iter().map(|r|r.1).collect();
    configure(f,&gateway,&mut capture,hubs[0].0,Configuration::Import {sources:sources.clone()},0,"three-sources",200).await;
    let three=observe(f,&gateway,&mut capture,&hubs,"three-sources").await;
    assert!(matches!(&three[0].1,State::Import {sources} if sources.len()==3 && sources.iter().all(|(_,n)|*n>0)));
    let old_budget=budget(f,&gateway,&hubs).await;
    // The fourth candidate has the same lawful owner/alliance, active positive
    // capacity and reachable real gate route as the successful first three.
    let candidates=workforce::get_networkable_hubs(resources(f),f.identity(0),hubs[0].0).await.unwrap();
    assert!(candidates.iter().any(|h|h.hub==hubs[4].0));
    assert!(matches!(&three[4].0,Configuration::Export {destination:None,amount} if *amount>0));
    capture.drain(&mut stream,"three-sources");let notice_count=capture.notices.len();
    configure(f,&gateway,&mut capture,hubs[0].0,Configuration::Import {sources:hubs[1..5].iter().map(|h|h.1).collect()},0,"four-source-refused",403).await;
    assert_eq!(observe(f,&gateway,&mut capture,&hubs,"four-source-refused").await,three);
    assert_eq!(budget(f,&gateway,&hubs).await,old_budget);
    capture.drain(&mut stream,"four-source-refused");assert_eq!(capture.notices.len(),notice_count);
    configure(f,&gateway,&mut capture,hubs[0].0,Configuration::Inactive,1,"wrong-corporation",403).await;
    configure(f,&gateway,&mut capture,hubs[0].0,Configuration::Inactive,2,"cross-alliance",403).await;
    for name in [wire_api::GET_CONFIGURATION,wire_api::GET_STATE,wire_api::GET_HUBS] {capture.send(&gateway,request(name,hubs[0].0),f.ids.account,f.ids.characters[2],"cross-alliance",hubs[0].0,403).await;}
    assert_eq!(observe(f,&gateway,&mut capture,&hubs,"authorization-refused").await,three);
    capture.drain(&mut stream,"authorization-refused");assert_eq!(capture.notices.len(),notice_count);
    // Disable every intermediate Hub, not merely a BFS-tree edge: no hidden
    // cross-edge can leave the non-adjacent first source connected.
    for &(hub,_) in &hubs[5..] {configure(f,&gateway,&mut capture,hub,Configuration::Inactive,0,"transit-broken",200).await;}
    let broken=observe(f,&gateway,&mut capture,&hubs,"transit-broken").await;
    assert!(matches!(&broken[1].1,State::Export {destination:None,amount} if *amount>0));
    assert!(matches!(&broken[0].1,State::Import {sources} if sources.iter().find(|(s,_)|*s==hubs[1].1).unwrap().1==0));
    budget(f,&gateway,&hubs).await;capture.drain(&mut stream,"transit-broken");
    for &(hub,_) in &hubs[5..] {configure(f,&gateway,&mut capture,hub,Configuration::Transit,0,"transit-restored",200).await;}
    assert_eq!(observe(f,&gateway,&mut capture,&hubs,"transit-restored").await,three);
    orbital(&gateway,f,orbitals[0],false).await;
    let off=observe(f,&gateway,&mut capture,&hubs,"capacity-deactivated").await;
    assert!(matches!(&off[1].1,State::Export {amount:0,..}));
    assert_eq!(budget(f,&gateway,&hubs).await[1].0,0);capture.drain(&mut stream,"capacity-deactivated");
    orbital(&gateway,f,orbitals[0],true).await;
    assert_eq!(observe(f,&gateway,&mut capture,&hubs,"capacity-restored").await,three);
    let (restore,original)=super::resources::resource_source();restore.publish_next(&original).await;
    assert_eq!(skyhooks::production::current().unwrap().major,2);
    assert_eq!(observe(f,&gateway,&mut capture,&hubs,"definitions-published").await,three);
    assert_eq!(budget(f,&gateway,&hubs).await,old_budget);capture.drain(&mut stream,"definitions-published");
    restart::lose_authority(f,hubs[1]).await;
    let lost=infinity_storage::dao::sovereignty::systems::read(&f.resources.db,hubs[1].1).await.unwrap().unwrap();
    assert!(lost.alliance_id.is_none() && lost.claim_corporation_id.is_none());
    // The revoked Hub itself is forbidden; every remaining current query must
    // already exclude its transfer without waiting for a notice consumer.
    capture.send(&gateway,request(wire_api::GET_STATE,hubs[1].0),f.ids.account,f.ids.characters[0],"authority-lost",hubs[1].0,403).await;
    let remaining:Vec<_>=hubs.iter().copied().filter(|h|h.0!=hubs[1].0).collect();
    let after=observe(f,&gateway,&mut capture,&remaining,"authority-lost").await;
    assert!(matches!(&after[0].1,State::Import {sources} if sources.iter().all(|(s,n)|*s!=hubs[1].1 || *n==0)));
    let candidates=workforce::get_networkable_hubs(resources(f),f.identity(0),hubs[0].0).await.unwrap();assert!(!candidates.iter().any(|h|h.hub==hubs[1].0));
    budget(f,&gateway,&remaining).await;capture.drain(&mut stream,"authority-lost");
    assert!(capture.notices.iter().any(|n|n["name"]==wire_api::wire::CONFIGURED));
    assert!(capture.notices.iter().any(|n|n["name"]==wire_api::wire::STATE_CHANGED));
    capture.save(&hubs);
    restart::record(f,&remaining,orbitals[1]).await;
    drop(restore);
}
pub(super) fn run_child(ids:Ids) {restart::run_children(ids);}
pub(super) async fn child() {restart::run().await;}
