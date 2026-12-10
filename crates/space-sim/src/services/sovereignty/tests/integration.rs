//! One process-owned Lua host and runtime for the Hub integration acceptance.
//! Run this exact ignored test alone: the production Lua host is a OnceLock.
mod fixture;
#[path="../../sov_upgrades/tests/terminal.rs"]
mod upgrade_terminal;
mod entosis;
mod historical;
mod scenarios;
mod native;
mod alliance_billing;
mod policy;
mod capture;
mod campaigns;
mod node_navigation;
#[cfg(feature = "tests-gateway")]
mod resources;
#[cfg(all(feature="tests-content",feature="tests-gateway"))]
#[path = "../../skyhooks/tests/flow.rs"]
mod skyhook_economy;
#[cfg(all(feature="tests-content",feature="tests-gateway"))]
#[path = "../../skyhooks/tests/fixture.rs"]
mod skyhook_fixture;
#[cfg(all(feature="tests-content",feature="tests-gateway"))]
#[path = "../../skyhooks/runtime_tests.rs"]
mod skyhook_runtime;
#[cfg(all(feature="tests-content",feature="tests-gateway"))]
#[path = "../../skyhooks/tests/restart.rs"]
mod skyhook_restart;
#[cfg(all(feature="tests-content",feature="tests-gateway"))]
#[path = "../../skyhooks/combat_tests.rs"]
mod skyhook_combat;
#[cfg(all(feature="tests-content",feature="tests-gateway"))]
mod cleanup;
#[cfg(all(feature="tests-content",feature="tests-gateway"))]
#[path="../../workforce/tests/flow.rs"]
mod workforce_flow;
#[cfg(all(feature="tests-content",feature="tests-gateway"))]
#[path="../../sov_upgrades/tests/gateway_flow.rs"]
mod upgrade_flow;
#[cfg(all(feature="tests-content",feature="tests-gateway"))]
#[path="../../sov_upgrades/tests/fixture.rs"]
mod upgrade_fixture;
#[cfg(all(feature="tests-content",feature="tests-gateway",feature="tests-services"))]
#[path="../../exploration/upgrades/tests/flow.rs"]
mod upgrade_site_flow;
#[cfg(all(feature="tests-content",feature="tests-gateway",feature="tests-combat",feature="tests-ships",feature="tests-services"))]
mod reconnaissance;
#[cfg(all(feature="tests-content",feature="tests-gateway",feature="tests-combat",feature="tests-ships",feature="tests-services"))]
#[path="../../mercenary_dens/tests.rs"]
mod mercenary_den_economy;

#[cfg(all(feature="tests-content",feature="tests-gateway",feature="tests-combat",feature="tests-ships",feature="tests-services"))]
#[test]
#[ignore = "dedicated initialized SDE/content DB, fixture evidence path, open initial vulnerability window; real paid durations; run alone"]
fn hub_analyzer_reconnaissance_and_paid_campaign_player_flow() {
    tracing_subscriber::fmt()
        .with_env_filter("off,infinity_server::space::sovereignty=warn,infinity_server::services::sovereignty=warn,infinity_server::services::skyhooks=warn,infinity_server::services::sov_upgrades=warn,infinity_server::services::workforce=warn,infinity_server::space::upgrade_effects=warn,infinity_server::services::hacking=info")
        .with_ansi(false).with_writer(std::io::stderr).try_init().expect("joint diagnostic WARN subscriber");
    run_scenario_options(|fixture|Box::pin(reconnaissance::run(fixture)),Duration::from_secs(14_400),false,Scenario::Reconnaissance);
}

#[cfg(all(feature="tests-content",feature="tests-gateway",feature="tests-combat",feature="tests-ships",feature="tests-services"))]
#[test]
#[ignore = "dedicated initialized SDE/content DB and unique fixture evidence path; real paid claims; run alone"]
fn hub_analyzer_reconnaissance_player_flow() {
    run_scenario_options(|fixture|Box::pin(reconnaissance::fast(fixture)),Duration::from_secs(3600),false,Scenario::Reconnaissance);
}

#[cfg(all(feature="tests-content",feature="tests-gateway",feature="tests-services"))]
#[test]
#[ignore = "requires dedicated initialized SDE/content and legal existing-online site clocks; run alone"]
fn sov_upgrade_combat_site_consumer() {
    run_scenario_options(|fixture|Box::pin(upgrade_site_flow::combat(fixture)),Duration::from_secs(480),false,Scenario::Upgrades);
}
#[cfg(all(feature="tests-content",feature="tests-gateway",feature="tests-services"))]
#[test]
#[ignore = "requires dedicated initialized SDE/content and legal existing-online site clocks; run alone"]
fn sov_upgrade_mining_site_consumer() {
    run_scenario_options(|fixture|Box::pin(upgrade_site_flow::mining(fixture)),Duration::from_secs(480),false,Scenario::Upgrades);
}
#[cfg(all(feature="tests-content",feature="tests-gateway",feature="tests-services"))]
#[test]
#[ignore = "requires dedicated initialized SDE/content and legal existing-online site clocks; run alone"]
fn sov_upgrade_exploration_site_consumer() {
    run_scenario_options(|fixture|Box::pin(upgrade_site_flow::exploration(fixture)),Duration::from_secs(480),false,Scenario::Upgrades);
}

#[cfg(all(feature="tests-content",feature="tests-gateway"))]
#[test]
#[ignore = "requires dedicated initialized SDE/content and real orbital activation; run alone"]
fn sov_upgrades_gateway_player_flow() {
    run_scenario_options(|fixture|Box::pin(upgrade_flow::run(fixture)),Duration::from_secs(14_400),false,Scenario::Upgrades);
}

#[cfg(all(feature="tests-content",feature="tests-gateway"))]
#[test]
#[ignore = "requires dedicated initialized SDE/content and isolated Lua sources; run alone"]
fn workforce_network_gateway_player_flow() {
    run_scenario_options(|fixture|Box::pin(workforce_flow::run(fixture)),Duration::from_secs(480),false,Scenario::Workforce);
}

#[cfg(all(feature="tests-content",feature="tests-gateway"))]
#[tokio::test]
#[ignore = "child stage of workforce flow; requires its original fixture identity"]
async fn workforce_network_restart_player_flow() {workforce_flow::child().await;}

#[cfg(all(feature="tests-content",feature="tests-gateway"))]
#[tokio::test]
#[ignore = "explicit offline cleanup only; requires complete original identity evidence and exclusive database access"]
async fn skyhook_recorded_runtime_fixture_cleanup() {cleanup::run().await;}

#[cfg(all(feature="tests-content",feature="tests-gateway"))]
#[test]
#[ignore = "requires dedicated initialized SDE/content; run alone in its own process and database"]
fn skyhook_persistent_combat_loss_and_restart_player_flow() {
    run_scenario_options(|fixture| Box::pin(skyhook_combat::run(fixture)),Duration::from_secs(240),false,Scenario::Combat);
}

#[cfg(all(feature="tests-content",feature="tests-gateway"))]
#[tokio::test]
#[ignore = "child stage of persistent skyhook combat; requires its committed loss identity"]
async fn skyhook_combat_restart_no_resurrection() {skyhook_combat::restart().await;}

#[cfg(all(feature="tests-content",feature="tests-gateway"))]
#[tokio::test]
#[ignore = "child stage of the real skyhook player flow; needs its recorded fixture identity"]
async fn skyhook_disabled_restart_player_flow() {skyhook_restart::run().await;}

#[cfg(all(feature="tests-content",feature="tests-gateway"))]
#[test]
#[ignore = "requires dedicated initialized SDE/content; real activation and production periods; run alone"]
fn skyhook_deploy_claim_acquire_extract_and_hub_loss_player_flow() {
    run_scenario_options(|fixture| Box::pin(skyhook_economy::run(fixture)), Duration::from_secs(14_400), false,Scenario::Economy);
}

#[cfg(all(feature="tests-content",feature="tests-gateway"))]
#[test]
#[ignore = "requires dedicated initialized SDE/content; real online link duration and pickup; run alone"]
fn skyhook_online_theft_and_pickup_player_flow() {
    run_scenario_options(|fixture|Box::pin(skyhook_runtime::short(fixture)),Duration::from_secs(1200),false,Scenario::RuntimeOnly);
}

#[cfg(feature = "tests-gateway")]
#[test]
#[ignore = "requires dedicated initialized SDE and retained content; run alone"]
fn resource_gateway_versions_and_owned_hub_player_flow() {
    run_scenario(|fixture| Box::pin(resources::run(fixture)));
}

use std::sync::{Arc, Mutex};
use std::time::Duration;
use std::{future::Future, pin::Pin};

#[test]
#[ignore = "requires a dedicated initialized INFINITY_TEST_DATABASE_URL and real SDE; run this exact test in its own process"]
fn hub_lifecycle_governance_integration() {
    run_scenario(|fixture| Box::pin(scenarios::run(fixture)));
}

#[test]
#[ignore = "requires a dedicated initialized INFINITY_TEST_DATABASE_URL and real SDE; run this exact test in its own process"]
fn overdue_alliance_neutralizes_claimed_hub_and_cancels_destruct() {
    run_scenario(|fixture| Box::pin(alliance_billing::run(fixture)));
}

#[test]
#[ignore = "requires a dedicated initialized INFINITY_TEST_DATABASE_URL and real SDE; run this exact test in its own process"]
fn capital_prime_and_frozen_window_player_flow() {
    run_scenario(|fixture| Box::pin(policy::run(fixture)));
}

#[test]
#[ignore = "requires a dedicated initialized INFINITY_TEST_DATABASE_URL and real SDE; run this exact test in its own process"]
fn reinforcement_campaign_attacker_and_defender_player_flow() {
    run_scenario(|fixture| Box::pin(campaigns::outcomes(fixture)));
}

#[test]
#[ignore = "requires a dedicated initialized INFINITY_TEST_DATABASE_URL and real SDE; run this exact test in its own process"]
fn campaign_source_transfer_restart_and_destruction_player_flow() {
    run_scenario(|fixture| Box::pin(campaigns::source_changes(fixture)));
}

#[test]
#[ignore = "requires a dedicated initialized INFINITY_TEST_DATABASE_URL, real SDE and a currently open initial vulnerability window; run alone in its own process and allow long real capture durations"]
fn command_nodes_native_navigation_and_entosis() {
    run_scenario_with_timeout(|fixture| Box::pin(node_navigation::run(fixture)), Duration::from_secs(7200), true);
}

fn run_scenario(run: for<'a> fn(&'a fixture::Fixture) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>>) {
    run_scenario_with_timeout(run, Duration::from_secs(240), false);
}

fn run_scenario_with_timeout(
    run: for<'a> fn(&'a fixture::Fixture) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>>,
    timeout: Duration,
    native_budget: bool,
) {
    run_scenario_options(run,timeout,native_budget,Scenario::Hub);
}
#[derive(Clone,Copy)]
enum Scenario {
    Hub,
    #[cfg(all(feature="tests-content",feature="tests-gateway",feature="tests-combat",feature="tests-ships",feature="tests-services"))]
    Reconnaissance,
    #[cfg(all(feature="tests-content",feature="tests-gateway"))]
    Economy,
    #[cfg(all(feature="tests-content",feature="tests-gateway"))]
    Combat,
    #[cfg(all(feature="tests-content",feature="tests-gateway"))]
    RuntimeOnly,
    #[cfg(all(feature="tests-content",feature="tests-gateway"))]
    Workforce,
    #[cfg(all(feature="tests-content",feature="tests-gateway"))]
    Upgrades,
    #[cfg(all(feature="tests-content",feature="tests-gateway",feature="tests-combat",feature="tests-ships",feature="tests-services"))]
    MercenaryDens,
    #[cfg(all(feature="tests-content",feature="tests-gateway",feature="tests-combat",feature="tests-ships",feature="tests-services"))]
    MercenaryTactical,
}
fn run_scenario_options(
    run: for<'a> fn(&'a fixture::Fixture) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>>,
    timeout: Duration, native_budget:bool, scenario:Scenario,
) {
    crate::tests::init_config();
    let state = Arc::new(Mutex::new(fixture::Recorded::default()));
    let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    let shared = state.clone();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| runtime.block_on(async {
        let mut task = tokio::spawn(async move {
            let fixture=match scenario {
                Scenario::Hub if native_budget=>fixture::Fixture::new_native(shared).await,
                Scenario::Hub=>fixture::Fixture::new(shared).await,
                #[cfg(all(feature="tests-content",feature="tests-gateway",feature="tests-combat",feature="tests-ships",feature="tests-services"))]
                Scenario::Reconnaissance=>fixture::Fixture::new_recon(shared).await,
                #[cfg(all(feature="tests-content",feature="tests-gateway"))]
                Scenario::Workforce=>fixture::Fixture::new_workforce(shared).await,
                #[cfg(all(feature="tests-content",feature="tests-gateway",feature="tests-combat",feature="tests-ships",feature="tests-services"))]
                Scenario::MercenaryDens=>fixture::Fixture::new_workforce(shared).await,
                #[cfg(all(feature="tests-content",feature="tests-gateway",feature="tests-combat",feature="tests-ships",feature="tests-services"))]
                Scenario::MercenaryTactical=>fixture::Fixture::new_mto(shared).await,
                #[cfg(all(feature="tests-content",feature="tests-gateway"))]
                _=>fixture::Fixture::new_skyhooks(shared).await,
            };
            run(&fixture).await;
        });
        let result = tokio::time::timeout(timeout, &mut task).await;
        if result.is_err() { task.abort(); let _ = task.await; }
        let world = state.lock().unwrap().world.clone();
        if let Some(world) = world { crate::space::sovereignty::close(&world); }
        let _fence = infinity_economy::market::lock().await;
        match result {
            Ok(Ok(())) => {},
            Ok(Err(error)) if error.is_panic() => std::panic::resume_unwind(error.into_panic()),
            Ok(Err(error)) => panic!("integration task cancelled: {error}"),
            Err(_) => panic!("Hub integration scenario timed out"),
        }
    })));
    // Dropping the owned runtime cancels actor and deferred tasks before fixture deletion.
    drop(runtime);
    let ids = state.lock().unwrap().ids;
    let groups=state.lock().unwrap().access_groups.clone();
    #[cfg(all(feature="tests-content",feature="tests-gateway"))]
    let result=if matches!(scenario,Scenario::Economy|Scenario::Combat|Scenario::RuntimeOnly|Scenario::Workforce) && result.is_ok() {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            match scenario {
                Scenario::Economy|Scenario::RuntimeOnly=>skyhook_restart::run_child(ids),
                Scenario::Combat=>skyhook_combat::run_child(ids),
                Scenario::Workforce=>workforce_flow::run_child(ids),
                _=>{},
            }
        }))
    } else {result};
    let cleanup_runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let cleanup = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| cleanup_runtime.block_on(async {
        let group_cleanup=fixture::cleanup_access_groups(&groups).await;
        #[cfg(all(feature="tests-content",feature="tests-gateway"))]
        let combat_cleanup=if matches!(scenario,Scenario::Combat) {skyhook_combat::cleanup(ids).await} else {Ok(())};
        #[cfg(all(feature="tests-content",feature="tests-gateway",feature="tests-combat",feature="tests-ships",feature="tests-services"))]
        let den_account_cleanup=if matches!(scenario,Scenario::MercenaryDens|Scenario::MercenaryTactical) {mercenary_den_economy::cleanup_fixture(ids).await} else {Ok(())};
        fixture::cleanup(ids).await;
        group_cleanup.unwrap();
        #[cfg(all(feature="tests-content",feature="tests-gateway"))]
        combat_cleanup.unwrap();
        #[cfg(all(feature="tests-content",feature="tests-gateway",feature="tests-combat",feature="tests-ships",feature="tests-services"))]
        den_account_cleanup.unwrap();
    })));
    if !matches!(scenario,Scenario::Hub) {
        fixture::record_outcome(&ids,&groups,result.is_ok(),cleanup.is_ok()).expect("record exact skyhook cleanup outcome");
    }
    if let Err(error) = cleanup {
        eprintln!("Hub integration fixture cleanup failed: {error:?}");
        if let Err(original) = result { std::panic::resume_unwind(original); }
        std::panic::resume_unwind(error);
    }
    if let Err(error) = result { std::panic::resume_unwind(error); }
}
