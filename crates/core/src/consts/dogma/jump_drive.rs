//! Direct-jump and ship-portal attributes from SDE dogma and cynoTravelSvc.py.
//! No state or calculations live in this constant catalogue.
/// Client dogma/const.py attributeCanJump.
pub const ATTR_CAN_JUMP: i32 = 861;
/// SDE jumpDriveConsumptionType.
pub const ATTR_JUMP_FUEL_TYPE: i32 = 866;
/// SDE jumpDriveRange, light years.
pub const ATTR_JUMP_RANGE: i32 = 867;
/// SDE jumpDriveConsumptionAmount, fuel units per light year.
pub const ATTR_JUMP_FUEL_AMOUNT: i32 = 868;
/// SDE jumpDriveCapacitorNeed, fraction of fitted capacitor capacity.
pub const ATTR_JUMP_CAPACITOR_NEED: i32 = 898;
/// SDE jumpFatigueMultiplier.
pub const ATTR_JUMP_FATIGUE_MULTIPLIER: i32 = 1971;
/// SDE jumpDriveTargetBeaconTypeList.
pub const ATTR_JUMP_TARGET_BEACON_LIST: i32 = 3317;
/// SDE cynosuralFieldSpawnRadius, arrival-volume radius in metres.
pub const ATTR_SPAWN_RADIUS: i32 = 2455;

/// Published ship portals: SDE type, effect, destination family and client
/// jumpPortalConsumptionMassFactor fallback (cynoTravelSvc.py).
pub const PORTALS: [(i32, i32, i32, f64); 3] = [
    (23953, 2152, 21094, 1.5e-9),
    (28652, 3674, 28650, 2e-7),
    (63140, 2152, 52696, 1e-9),
];
/// SDE jumpPortalConsumptionMassFactor.
pub const ATTR_PORTAL_MASS_FACTOR: i32 = 1001;
/// SDE jumpPortalConsumptionAmount.
pub const ATTR_PORTAL_FUEL_ADD: i32 = 2793;
/// SDE jumpPortalPassengerAttribute.
pub const ATTR_PORTAL_PASSENGER_ATTRIBUTE: i32 = 3318;
/// SDE jumpPortalJumpFatigueMultiplier.
pub const ATTR_PORTAL_FATIGUE_MULTIPLIER: i32 = 1972;
/// SDE jumpPortalEligible; absent values permit ordinary bridge passage.
pub const ATTR_PORTAL_ELIGIBLE: i32 = 3319;
/// SDE covertJumpPortalEligible; absent values deny covert passage.
pub const ATTR_COVERT_PORTAL_ELIGIBLE: i32 = 3320;
/// SDE industrialJumpPortalEligible; absent values deny industrial passage.
pub const ATTR_INDUSTRIAL_PORTAL_ELIGIBLE: i32 = 3325;
/// Client jump portal surface-distance limit, metres.
pub const BRIDGE_RANGE_M: f64 = 2500.0;
/// SDE conduitJumpFuelConsumptionAmount, fuel units per light year.
pub const ATTR_CONDUIT_FUEL_AMOUNT: i32 = 3131;
/// SDE conduitJumpMaxPassengers.
pub const ATTR_CONDUIT_PASSENGERS: i32 = 3133;
/// SDE conduitJumpPassengerAttribute.
pub const ATTR_CONDUIT_PASSENGER_ATTRIBUTE: i32 = 3321;
/// SDE black-ops Conduit passenger eligibility, selected by attribute 3321.
pub const ATTR_BLACK_OPS_CONDUIT_ELIGIBLE: i32 = 3322;
/// SDE industrial Conduit passenger eligibility, selected by attribute 3321.
pub const ATTR_INDUSTRIAL_CONDUIT_ELIGIBLE: i32 = 3324;
/// SDE isCarrierJumpConduitPassenger, selected by attribute 3321; defaults to 1,
/// with explicit zero values excluding ineligible hulls.
pub const ATTR_CARRIER_CONDUIT_ELIGIBLE: i32 = 5682;
/// Client cynoTravelSvc.py Conduit passenger surface-distance limit, metres.
pub const CONDUIT_RANGE_M: f64 = 10_000.0;
