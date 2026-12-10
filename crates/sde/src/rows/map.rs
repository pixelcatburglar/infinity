//! Canonical map jump and native station-standing restriction projections.
//! Client `evestations/standingsrestriction.py` consumes the service thresholds;
//! parsing belongs to the map constructor, not database decoding here.

pub struct Jump {
    pub from_solar_system_id: i64,
    pub to_solar_system_id: i64,
}
/// Raw owner-keyed service thresholds from `sde_native.stationstandingsrestrictions`.
pub struct StationStandingRestriction {
    pub owner: Option<String>,
    pub services: Option<String>,
}

/// Startup naming inputs for `eveCfg.py` celestial and NPC station formatters.
/// Language slots are English and Chinese; missing text stays absent.
pub struct LocationNaming {
    pub item_id: i64,
    pub system_id: Option<i64>,
    pub group_id: Option<i32>,
    pub celestial_index: Option<i64>,
    pub orbit_index: Option<i64>,
    pub orbit_id: Option<i64>,
    pub station: bool,
    pub use_operation_name: bool,
    pub destination_system: Option<i64>,
    pub explicit_name: [Option<String>; 2],
    pub type_name: [Option<String>; 2],
    pub corporation_name: [Option<String>; 2],
    pub operation_name: [Option<String>; 2],
}

/// Only the client map format labels, not a general localization engine.
pub struct LocationLabel {
    pub label: String,
    pub text: [Option<String>; 2],
}

/// An explicitly localized identity: map division, system, entity or NPC agent.
pub struct LocationName {
    pub item_id: i64,
    pub text: [Option<String>; 2],
}
