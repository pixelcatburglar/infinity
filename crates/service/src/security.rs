//! Shared high-security classification from loaded SDE and operator Crimewatch policy.
//! No actor state or persistence is queried.
/// Whether `system` is high-security space under `config.crimewatch.highsec_threshold`;
/// unknown systems and missing security rows are not high-sec.
pub fn highsec_system(sde: &infinity_sde::Sde, system: i64) -> bool {
    sde.map.system(system).and_then(|s| s.security)
        .is_some_and(|security| security >= infinity_config::game().crimewatch.highsec_threshold)
}
