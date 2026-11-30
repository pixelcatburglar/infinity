//! Fighter class identifiers and recovery distances shared by server consumers.

/// Client inventorycommon/const.py `groupSupportFighter`.
pub const GROUP_SUPPORT_FIGHTER: i32 = 1537;
/// Client inventorycommon/const.py `groupLightFighter`.
pub const GROUP_LIGHT_FIGHTER: i32 = 1652;
/// Client inventorycommon/const.py `groupHeavyFighter`.
pub const GROUP_HEAVY_FIGHTER: i32 = 1653;
/// Client inventorycommon/const.py `groupStructureHeavyFighter`.
pub const GROUP_STRUCTURE_HEAVY_FIGHTER: i32 = 4779;
/// Client inventorycommon/const.py `groupStructureLightFighter`.
pub const GROUP_STRUCTURE_LIGHT_FIGHTER: i32 = 4777;
/// Client inventorycommon/const.py `groupStructureSupportFighter`.
pub const GROUP_STRUCTURE_SUPPORT_FIGHTER: i32 = 4778;
/// Fighter recovery contact range, in metres between surfaces.
pub const FIGHTER_SCOOP_RANGE: f64 = 5_000.0;
/// Fighter minimum warp distance, in metres (300 km domain).
pub const FIGHTER_MIN_WARP_DISTANCE: f64 = 300_000.0;
