use infinity_sde::map::{Map, SolarSystem};

#[test]
fn empire_boundary_is_positive_security_only() {
    let systems = [0.3, 0.0, -0.2].into_iter().enumerate().map(|(index, security)| SolarSystem {
        solar_system_id: index as i64 + 1, name: None, constellation_id: None, region_id: None,
        faction_id: None, security: Some(security), x: None, y: None, z: None,
    }).collect();
    let map = Map::from_rows(systems, Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new()).unwrap();
    let mut sde = infinity_sde::testing::empty(crate::sde::dbuff::BINDING_BYTES, crate::tests::SUPER_WEAPON_CONTENT);
    sde.map = map;
    // Client security-class boundary: empire space is strictly positive
    // security; exactly zero, negative and unknown systems are not.
    for (system, expected) in [(1, true), (2, false), (3, false), (i64::MAX, false)] {
        assert_eq!(crate::services::crimewatch::empire_system(&sde, system), expected, "system {system}");
    }
}
