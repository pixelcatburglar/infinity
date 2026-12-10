//! Real analyzers, paid sovereignty attack and committed upgrade disclosure.
//! Uses the ordinary dedicated Hub fixture and an explicit already-active orbital
//! initial world; does not claim to test orbital deployment or native GUI rendering.
mod paid;
mod refusals;
mod initial;
mod analyzer_context;
use super::{fixture::Fixture, native, skyhook_fixture, upgrade_terminal};
use crate::{client::Client, services::{hacking::tests::{board, failures}, sov_upgrades::{model::{Resources, UpgradeConfiguration, ONLINE}, operations}, sovereignty::lifecycle}};
use infinity_storage::dao::{items, sov_upgrades as upgrades, sovereignty::{campaigns, capture, nodes, policy, structures, systems}};
use infinity_core::consts::{FLAG_CARGO, GROUP_SOLAR_SYSTEM};
use infinity_wire::macho::Address;
use marshal::Value;

fn resources(f: &Fixture) -> Resources {
    Resources { db:f.resources.db.clone(),sde:f.resources.sde.clone(),world:f.resources.world.clone() }
}

/// Decode only the actual DirectClient packets queued by the production Client.
fn disclosures(client: &mut Client) -> Vec<Value> {
    std::mem::take(&mut client.outbox).into_iter().filter_map(|packet| {
        if !matches!(&packet.destination, Address::Broadcast { broadcast_id, .. } if broadcast_id.as_text().as_deref()==Some("OnSovHubHacked")) { return None; }
        let body = packet.body[0].items().unwrap();
        let payload = marshal::loads(body[1].as_bytes().unwrap()).unwrap();
        Some(payload.items().unwrap()[1].clone())
    }).collect()
}

async fn activate(f: &Fixture, client: &mut Client, analyzer: usize, hub: i64, stage:&str) {
    use std::sync::atomic::{AtomicU64,Ordering};
    static SEQUENCE:AtomicU64=AtomicU64::new(0);
    let sequence=SEQUENCE.fetch_add(1,Ordering::Relaxed)+1;
    let module=f.ids.analyzers[analyzer];
    analyzer_context::observe(f,client,module,hub,stage,sequence,"before").await;
    let system = client.session.int("solarsystemid2").unwrap();
    let bind = Value::tuple([Value::Int(system),Value::Int(GROUP_SOLAR_SYSTEM)]);
    let result=native::call(client,"dogmaIM","Activate",&[Value::Int(module),Value::str("doHacking"),Value::Int(hub)],
        true,Some(&bind),&Value::None).await;
    if let Err(error)=&result {
        eprintln!("recon analyzer Activate error sequence={sequence} stage={stage} error={error:?}");
        analyzer_context::observe(f,client,module,hub,stage,sequence,"error").await;
    }
    result.unwrap();
    assert!(disclosures(client).is_empty(),"activation alone never discloses upgrades");
}
async fn quit(client: &mut Client) -> Result<Value,infinity_service::call::CallError> {
    native::call(client,"hackingMgr","QuitHackingAttempt",&[],false,None,&Value::None).await
}

async fn expected(f: &Fixture, hub: i64) -> serde_json::Value {
    let rows = upgrades::upgrades(&f.resources.db,hub).await.unwrap();
    serde_json::json!({"sovHubID":hub,"upgrades":rows.iter().map(|row|
        serde_json::json!({"typeID":row.type_id,"powerState":row.power_state})).collect::<Vec<_>>()})
}
fn assert_disclosure(args: &Value, expected: &serde_json::Value) {
    let rows = expected["upgrades"].as_array().unwrap();
    assert_eq!(*args,Value::tuple([Value::Int(expected["sovHubID"].as_i64().unwrap()),Value::list(rows.iter().map(|row|
        infinity_service::values::keyval([("typeID",Value::Int(row["typeID"].as_i64().unwrap())),("powerState",Value::Int(row["powerState"].as_i64().unwrap()))])))]));
}
async fn success(f: &Fixture, client: &mut Client, analyzer: usize, hub: i64, id: &str) -> serde_json::Value {
    // Board generation is random. A real loss permits another ordinary attempt;
    // no board is replaced, seeded, strengthened or forced to win by this test.
    let committed = expected(f,hub).await;
    for attempt in 0..32 {
        activate(f,client,analyzer,hub,&format!("{id}/attempt-{attempt}")).await;
        board::win(client).await.unwrap();
        let values = disclosures(client);
        if values.is_empty() { continue; }
        assert_eq!(values.len(),1,"only the actual hacker receives one terminal disclosure");
        assert_disclosure(&values[0],&committed);
        assert_eq!(expected(f,hub).await,committed,"recon never modifies installed state");
        quit(client).await.unwrap();
        assert!(disclosures(client).is_empty(),"completed games cannot disclose twice on quit");
        return serde_json::json!({"id":id,"event":"OnSovHubHacked","marshal_hex":marshal::dumps(&values[0]).iter().map(|b|format!("{b:02x}")).collect::<String>(),"expected":committed});
    }
    panic!("real legal analyzer failed to win any generated board");
}

async fn modifiers(f: &Fixture, present: bool) {
    let system=f.ids.systems[0];
    tokio::time::timeout(std::time::Duration::from_secs(30),async {
        while f.resources.world.with(system,|actor|!actor.upgrade_modifiers().is_empty()).await.unwrap()!=present {
            assert!(f.resources.world.after(system,100).await);
        }
    }).await.expect("committed upgrade effects must reach the real actor");
}

pub(super) async fn run(f: &Fixture) {
    scene(f,true).await;
}

pub(super) async fn fast(f:&Fixture) {
    scene(f,false).await;
}

async fn scene(f:&Fixture,joint:bool) {
    let r = &f.resources;
    let system = f.ids.systems[0];
    if joint { initial::policy(f).await; }
    let durations=paid::durations(f).await;
    if !joint {
        let hub_seconds=r.sde.sovereignty.hub().capture.capture_time_seconds;
        let upper=2.0*hub_seconds+2.0*(durations[0]+durations[2])+540.0+600.0;
        eprintln!("recon fast budget: H={hub_seconds}s D={durations:?}s two neutral paid claims, no campaign; upper_with_600s_other_work={upper}s");
        assert!(upper<=3600.0,"real fixture budget exceeds this exact's one-hour window");
    }
    // Existing active capacity is an explicit initial-world premise, before any
    // target claim or upgrade operation, not a manufactured terminal outcome.
    let (_,orbital) = skyhook_fixture::capacity_ready(f,system).await;
    crate::services::skyhooks::recovery::restore(&r.db,&r.sde,&r.world).await.unwrap();
    if joint {
        paid::deploy_claim(f,1,f.ids.sources[1]).await;
        assert_eq!(policy::read(&r.db,f.ids.alliances[0]).await.unwrap().unwrap().current_capital_system,Some(f.ids.systems[1]));
    }
    let hub = paid::deploy_claim(f,0,f.ids.sources[0]).await;
    if joint { assert_ne!(policy::read(&r.db,f.ids.alliances[0]).await.unwrap().unwrap().current_capital_system,Some(system)); }
    paid::near(f,0,system,hub).await;
    let (mut hacker,_peer) = native::client(f,0,system).await;
    let (mut spectator,_spectator_peer) = native::client(f,2,system).await;
    let (spectator_tx,mut spectator_notices) = tokio::sync::mpsc::unbounded_channel();
    r.world.register_pilot(f.ids.characters[2],spectator_tx);
    let empty = success(f,&mut hacker,1,hub,"empty").await;
    assert!(empty["expected"]["upgrades"].as_array().unwrap().is_empty());
    let before = structures::snapshots(&r.db,Some(system),None).await.unwrap().remove(0);
    let assets = upgrade_terminal::install(f,&before).await;
    let first = upgrades::upgrades(&r.db,hub).await.unwrap().remove(0).type_id;
    let definitions = crate::lua::current_sov_upgrades().unwrap();
    let infrastructure = upgrades::read(&r.db,hub).await.unwrap().unwrap();
    let second = definitions.upgrades.iter().filter(|d| d.type_id!=first
        && d.power_required>0 && d.power_required<=infrastructure.power && d.workforce_required<=infrastructure.workforce
        && d.effects.iter().any(|effect|matches!(effect,crate::lua::content::sov_upgrades::Effect::SystemModifier { .. })))
        .min_by_key(|d|(d.workforce_required,d.power_required,d.type_id)).expect("initial capacity supports a real system modifier");
    let source = items::transfers::insert(&r.db,second.type_id,f.ids.characters[0],f.ids.ships[0],FLAG_CARGO,1).await.unwrap();
    for requirement in &second.fuel {
        let amount = requirement.startup + requirement.per_hour * 4;
        let stock = items::transfers::insert(&r.db,requirement.type_id,f.ids.characters[0],f.ids.ships[0],FLAG_CARGO,amount).await.unwrap();
        crate::services::sov_upgrades::fuel::add(resources(f),f.identity(0),hub,stock,amount).await.unwrap();
    }
    let mut ordered = vec![first,second.type_id]; ordered.sort_unstable_by(|a,b|b.cmp(a));
    operations::process_configuration(resources(f),f.identity(0),hub,vec![source],ordered.iter().map(|&type_id|
        UpgradeConfiguration { type_id,online:type_id==second.type_id }).collect()).await.unwrap();
    let installed = upgrades::upgrades(&r.db,hub).await.unwrap();
    assert_eq!(installed.iter().map(|row|row.type_id).collect::<Vec<_>>(),ordered);
    assert_eq!(installed.iter().find(|row|row.type_id==second.type_id).unwrap().power_state,ONLINE);
    let allocated = upgrades::read(&r.db,hub).await.unwrap().unwrap();
    assert!(allocated.power_allocated>0,"joint withdrawal starts with a real nonzero allocation");
    modifiers(f,true).await;
    let populated = success(f,&mut hacker,0,hub,"populated").await;
    // Both analyzer families must consume the same installed ordering.
    success(f,&mut hacker,1,hub,"relic-ordered").await;
    activate(f,&mut hacker,0,hub,"quit").await;
    quit(&mut hacker).await.unwrap();
    assert!(disclosures(&mut hacker).is_empty(),"a playing quit discloses nothing");
    activate(f,&mut hacker,0,hub,"loss").await;
    failures::lose(&mut hacker).await;
    assert!(disclosures(&mut hacker).is_empty(),"a real virus loss discloses nothing");
    assert!(disclosures(&mut spectator).is_empty());
    assert!(!std::iter::from_fn(||spectator_notices.try_recv().ok()).any(|(event,_)|event=="OnSovHubHacked"));
    if let Some(path) = std::env::var_os("INFINITY_SOV_RECON_CAPTURE") {
        std::fs::write(path,serde_json::to_vec_pretty(&serde_json::json!({"schema":"sov-hub-reconnaissance-production-capture-v1","fixture":"real-gameplay","records":[populated,empty]})).unwrap()).unwrap();
    }
    // Retain the admitted epoch through an ordinary same-alliance corp transfer.
    let mut ready = false;
    for attempt in 0..32 {
        activate(f,&mut hacker,0,hub,&format!("ready/attempt-{attempt}")).await;
        if board::ready(&mut hacker).await.unwrap() { ready = true; break; }
        assert!(disclosures(&mut hacker).is_empty());
    }
    assert!(ready,"a legal generated board must reach a one-attack core before the epoch changes");
    lifecycle::transfer(r.clone(),f.identity(0),hub,f.ids.corps[0],f.ids.corps[1]).await.unwrap();
    let transferred = systems::read(&r.db,system).await.unwrap().unwrap();
    assert_eq!(transferred.ownership_epoch,before.system.ownership_epoch,"same-alliance corp transfer preserves the epoch");
    upgrade_terminal::transferred(f,&assets).await;
    if !joint {
        refusals::run(f,&mut hacker,hub,before.system.ownership_epoch).await;
        return;
    }
    assert!(disclosures(&mut hacker).is_empty(),"transfer alone discloses nothing");
    let campaign = paid::open_campaign(f,hub).await;
    let pin = crate::lua::retained_content(&campaign.content_namespace,&campaign.content_version).unwrap();
    let terms = pin.campaign().unwrap();
    let count = (campaign.defender_score + terms.score_per_node - 1) / terms.score_per_node;
    let node_seconds = r.sde.sovereignty.command_node().unwrap().capture.capture_time_seconds * campaign.adm;
    // An enemy may first neutralize a full defender meter, then fill its own.
    let paid_work_bound = 2.0 * node_seconds;
    // Three neutral claims, one double-score enemy Hub endpoint and N nodes.
    // Each stage allows target lock 60s, warmup admission 30s, warmup D+30s,
    // capture C+D+120s and module retirement 30s: C+2D+270s.
    let hub_seconds=r.sde.sovereignty.hub().capture.capture_time_seconds;
    let upper=hub_seconds*5.0 + paid_work_bound*count as f64
        + 2.0*(durations[0]+durations[1]*2.0+durations[2]*(count+1) as f64)
        + 270.0*(count+4) as f64 + 600.0;
    eprintln!("recon joint budget: H={hub_seconds}s base_node_seconds={node_seconds}s paid_work_bound={paid_work_bound}s ADM={} nodes={count} D={durations:?}s pilots=1/stage upper_with_600s_other_work={upper}s",campaign.adm);
    assert!(upper<=14_400.0,"real fixture budget exceeds this exact's four-hour window");
    for _ in 0..count {
        let node = nodes::list(&r.db,Some(campaign.campaign_id),None).await.unwrap().remove(0);
        let anchor = capture::read(&r.db,node.item_id).await.unwrap().unwrap();
        paid::capture(f,2,node.system_id,node.item_id,paid_work_bound,anchor.defensive_regen_rate/campaign.adm).await;
    }
    let won = campaigns::read(&r.db,campaign.campaign_id).await.unwrap().unwrap();
    assert_eq!((won.state,won.defender_score),(3,0));
    assert!(structures::read(&r.db,hub).await.unwrap().is_none());
    assert!(upgrades::read(&r.db,hub).await.unwrap().is_none());
    assert!(upgrades::upgrades(&r.db,hub).await.unwrap().is_empty());
    modifiers(f,false).await;
    for row in &installed {
        if let Some(item)=items::loading::load_items(&r.db,items::loading::ItemQuery::Id(row.item)).await.unwrap().first() {
            assert_eq!((item.owner_id,item.type_id,item.quantity),(f.ids.corps[1],row.type_id,1));
            assert_ne!(item.location_id,hub);
            assert!(items::loot_rights::root(&r.db,item.location_id).await.unwrap().unwrap().rights.unwrap().rights.abandoned);
        }
    }
    assert!(board::win(&mut hacker).await.is_err(),"a target destroyed before the final legal core attack cannot disclose");
    assert!(disclosures(&mut hacker).is_empty());
    let physical = upgrade_terminal::destroyed(f,&assets).await;
    assert!(quit(&mut hacker).await.is_err(),"destroyed target never authorizes a Won retry");
    assert!(disclosures(&mut hacker).is_empty());
    assert_eq!(upgrade_terminal::destroyed(f,&assets).await,physical,"stale hack retry cannot duplicate drops");
    assert!(infinity_storage::dao::skyhooks::read(&r.db,orbital).await.unwrap().is_some(),"independent orbital survives Hub loss");
    // The remaining real Hub stack belongs to pilot 1; deployment and its
    // subsequent paid claim use the same ordinary neutral-Hub operation again.
    paid::placement::place(f,1,system,super::fixture::star_position(&r.sde,system)).await;
    let replacement = paid::deploy_claim(f,1,f.ids.sources[1]).await;
    assert_ne!(replacement,hub);
    let new_state = systems::read(&r.db,system).await.unwrap().unwrap();
    assert!(new_state.ownership_epoch>transferred.ownership_epoch);
    assert!(upgrades::upgrades(&r.db,replacement).await.unwrap().is_empty());
    assert!(quit(&mut hacker).await.is_err());
    assert!(disclosures(&mut hacker).is_empty(),"new Hub cannot revive the original target authorization");
}
