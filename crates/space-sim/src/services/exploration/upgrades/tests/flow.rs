//! Three isolated real consumer scenes over a legal historical initial source.
//! The historical premise is explicit, not natural waiting or a timer override.
use super::{fixture::Fixture, native, upgrade_fixture};
use crate::{lua::content::sov_upgrades::SiteFamily, services::exploration::upgrades::tests as consumer};
use infinity_core::time::{filetime_now, filetime_ticks_from_seconds};
use infinity_storage::dao::exploration;
use std::collections::HashSet;

pub(super) async fn combat(f:&Fixture) { run(f,SiteFamily::MinorThreat).await; }
pub(super) async fn mining(f:&Fixture) { run(f,SiteFamily::Mining).await; }
pub(super) async fn exploration(f:&Fixture) { run(f,SiteFamily::Exploration).await; }
async fn baseline(f:&Fixture,system:i64)->HashSet<i64> {
    exploration::sites(&f.resources.db,system).await.unwrap().into_iter().map(|site|site.id).collect()
}
async fn run(f:&Fixture,family:SiteFamily) {
    let system=f.ids.systems[0];
    let mut scenes=vec![(system,baseline(f,system).await)];
    let result=crate::tests::catch_scenario(async {
    // This is a complete lawful initial historical claim. Its timestamp is
    // supplied when the fixture creates rows, never rewritten after a claim.
    let claimed_at=filetime_now()-filetime_ticks_from_seconds(128*24*60*60);
    let pin=crate::lua::content_policy("sov_upgrades").unwrap();
    let definition=consumer::select_definition(&f.resources.sde,pin.sov_upgrades().unwrap(),system,family,None);
    let (hub,_orbital)=upgrade_fixture::historical_site_capacity(f,claimed_at,
        definition.power_required,definition.workforce_required).await;
    // Initialize the empty infrastructure through the authorized player operation,
    // before admitting the initial historical source and any eligible site clock.
    let r=crate::services::sov_upgrades::model::Resources {db:f.resources.db.clone(),sde:f.resources.sde.clone(),world:f.resources.world.clone()};
    crate::services::sov_upgrades::operations::process_configuration(r.clone(),f.identity(0),hub,Vec::new(),Vec::new()).await.unwrap();
    let mut seed=consumer::initial(&f.resources,hub,family,f.ids.characters[0],f.ids.ships[0],f.ids.modules[0],f.ids.station).await;
    let (site,destination,position)=consumer::generated(&f.resources.db,&f.resources.world,hub,seed.type_id).await;
    if !scenes.iter().any(|(system,_)|*system==destination) {scenes.push((destination,baseline(f,destination).await));}
    f.install_pilot_in_system(0,destination,[position[0]+1_000_000.0,position[1],position[2]]).await;
    let (mut client,_peer)=native::client(f,0,destination).await;
    consumer::warp(&mut client,site).await;
    match family {
        SiteFamily::MinorThreat|SiteFamily::MajorThreat=>consumer::combat(&mut client,site,seed.combat_loadout.as_ref().unwrap()).await,
        SiteFamily::Mining=>{
            consumer::mining(&mut client,site,seed.module.unwrap()).await;
            consumer::finish_mining(&mut client,&mut seed).await;
        }
        SiteFamily::Exploration=>{
            let (extra,destination,position)=consumer::exploration(&mut client,hub,site).await;
            if !scenes.iter().any(|(system,_)|*system==destination) {scenes.push((destination,baseline(f,destination).await));}
            f.install_pilot_in_system(0,destination,[position[0]+1_000_000.0,position[1],position[2]]).await;
            let (mut extra_client,_extra_peer)=native::client(f,0,destination).await;
            consumer::warp(&mut extra_client,extra).await;
            consumer::take_escalation(&mut extra_client,extra).await;
            // Separate initial-fixture positive sample: this does not claim
            // that a naturally generated upgrade escalation must drop a BPC.
            let (positive,destination,position)=consumer::prepared_blueprint(&f.resources,hub,site).await;
            if !scenes.iter().any(|(system,_)|*system==destination) {scenes.push((destination,baseline(f,destination).await));}
            f.install_pilot_in_system(0,destination,[position[0]+1_000_000.0,position[1],position[2]]).await;
            let (mut positive_client,_positive_peer)=native::client(f,0,destination).await;
            consumer::warp(&mut positive_client,positive).await;
            consumer::take_blueprint(&mut positive_client,positive).await;
        }
    }
    crate::services::sov_upgrades::operations::uninstall(r,f.identity(0),hub,seed.type_id).await.unwrap();
    crate::services::exploration::upgrades::reconcile(&f.resources.db,&f.resources.world,hub).await.unwrap();
    assert!(infinity_storage::dao::sov_upgrades::sites::list(&f.resources.db,hub).await.unwrap().iter().all(|clock|!clock.eligible));
    }).await;
    // Dedicated fixture teardown also cancels remaining exact-source jobs and
    // earned retirement scenes. Remove only generic sites this scene loaded.
    for (system,baseline) in scenes {
        consumer::cleanup_generated(&f.resources.db,&f.resources.world,system,&baseline).await;
    }
    result.unwrap();
}
