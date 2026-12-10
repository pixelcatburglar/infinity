//! Actor-level scan visibility and real cloak action scenarios; no database.
use super::*;
use crate::space::system::tests::ball;
use infinity_sde::space_components::{ComponentDefinition, cyno::CynoDefinition, remaining::RemainingDefinition};

const BLOCKER: i64 = 10;
const OBSERVATORY: i64 = 20;
const SHIP: i64 = 30;
const MODULE: i64 = 40;

fn profile(behaviour: Behaviour) -> RemainingDefinition {
    RemainingDefinition {
        deploy: CynoDefinition {
            deploy_range_m: 1000.0, own_group_m: 0.0, control_tower_m: 0.0,
            ess_m: 0.0, stargate_m: 0.0, station_m: 0.0, inhibition_range_m: None,
            max_security: 0.5, activate_seconds: 1, decay_seconds: 10000,
            requires_fleet: false, disallow_if_cyno_blocked: false,
            disallow_in_warp_disrupted_dungeon: false, disallow_in_abyss: true,
            disallow_in_wormhole: true, disallow_in_triglavian: false,
        },
        behaviour, wormhole_m: 0.0, max_per_system: None,
        suspect_when_deployed: false, always_global: false,
    }
}

fn system() -> System {
    let mut sde = infinity_sde::testing::types::combat_fixture(infinity_sde::testing::empty(
        crate::sde::dbuff::BINDING_BYTES, crate::tests::SUPER_WEAPON_CONTENT));
    let components = &mut Arc::get_mut(&mut sde).unwrap().space_components;
    components.insert_definition(2, ComponentDefinition::Remaining(profile(Behaviour::ScanBlocker { range_m: 20000.0 })));
    components.insert_definition(3, ComponentDefinition::Remaining(profile(Behaviour::Observatory {
        interval_seconds: 1200, decloak_probability: 0.4,
    })));
    let mut system = System::new(1, Arc::default(), 1000);
    system.projection_sde = Some(sde);
    for (id, ty, x) in [(BLOCKER, 2, 0.0), (OBSERVATORY, 3, 50000.0), (SHIP, 1, 10000.0)] {
        let mut value = ball(id, (id == SHIP).then_some(SHIP), x);
        value.type_id = ty;
        system.insert(value);
    }
    for item in [BLOCKER, OBSERVATORY] {
        let now = filetime_from_unix_ms(system.ms);
        let lifecycle = Lifecycle { phase: PHASE_ACTIVE, phase_started_at: now, phase_ready_at: now,
            expires_at: now + infinity_core::time::filetime_ticks_from_seconds(10000),
            last_interaction_at: now, revision: 0 };
        system.admit_deployable(item, item, 1, lifecycle, lifecycle, 0.0, 0, 10000,
            String::new(), String::new(), None);
        assert!(system.install_remaining_deployable(item));
    }
    system
}

#[test]
fn inhibitor_hides_ships_and_departure_restores_scan_visibility() {
    let mut system = system();
    assert!(system.scan_blocked(SHIP));
    assert!(!system.scan_blocked(BLOCKER));
    assert!(!system.scan_blocked(OBSERVATORY));
    system.reclaim_deployable(BLOCKER);
    assert!(!system.scan_blocked(SHIP));
    // Cold admission uses the same installation path and restores inhibition.
    let now = filetime_from_unix_ms(system.ms);
    let lifecycle = Lifecycle { phase: PHASE_ACTIVE, phase_started_at: now, phase_ready_at: now,
        expires_at: now + infinity_core::time::filetime_ticks_from_seconds(10000), last_interaction_at: now, revision: 0 };
    system.admit_deployable(BLOCKER, 11, 1, lifecycle, lifecycle, 0.0, 0, 10000,
        String::new(), String::new(), None);
    assert!(system.install_remaining_deployable(BLOCKER));
    assert!(system.scan_blocked(SHIP));
    system.tick(10001000);
    assert!(!system.scan_blocked(SHIP));
}

#[test]
fn observatory_respects_stability_probability_and_recloak_refresh() {
    let mut system = system();
    let cloak = Arc::new(AtomicBool::new(false));
    assert!(system.begin_module_cloak(SHIP, MODULE, cloak.clone(), 0, 0, |_| true, None));
    system.tick(2000);
    let pulse = system.deployable(OBSERVATORY).unwrap().remaining_pulse.clone().unwrap();
    system.observatory_pulse(OBSERVATORY, OBSERVATORY, &pulse, || panic!("stable cloak must not roll"));
    assert!(system.has_module_cloak(SHIP));
    // Advance actor time, not wall time; queued cloak success starts protection.
    system.tick(902000);
    system.observatory_pulse(OBSERVATORY, OBSERVATORY, &pulse, || 0.9);
    assert!(system.has_module_cloak(SHIP));
    system.observatory_pulse(OBSERVATORY, OBSERVATORY, &pulse, || 0.0);
    assert!(!system.has_module_cloak(SHIP));
    assert!(cloak.load(Ordering::Relaxed));
    system.tick(903000);
    assert_eq!(system.ball(SHIP).unwrap().cloak, 0);
    let refreshed = Arc::new(AtomicBool::new(false));
    assert!(system.begin_module_cloak(SHIP, MODULE, refreshed, 0, 0, |_| true, None));
    system.tick(904000);
    system.observatory_pulse(OBSERVATORY, OBSERVATORY, &pulse, || panic!("recloak refreshes stability"));
    assert!(system.has_module_cloak(SHIP));
    system.tick(10001000);
    system.observatory_pulse(OBSERVATORY, OBSERVATORY, &pulse, || panic!("expired source must not roll"));
    assert!(system.has_module_cloak(SHIP));
    system.reclaim_deployable(OBSERVATORY);
    assert!(pulse.load(Ordering::Relaxed));
    system.observatory_pulse(OBSERVATORY, OBSERVATORY, &pulse, || panic!("retired source must not roll"));
    assert!(system.has_module_cloak(SHIP));
}
