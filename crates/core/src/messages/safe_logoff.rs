//! Localization label identifiers for safe ship logoff.
//! `menuFunctions.SafeLogoff` and `gameui.OnSafeLogoff*` localize these paths.
//! Identifiers are confirmed against the client localization catalogue; no
//! translated client text or persistent state is stored here.

pub const INVALID_REQUEST: &str = "安全登出请求无效。";
pub const NOT_IN_SPACE: &str = "只能在太空中安全登出。";
pub const CONDITION_IN_PROGRESS: &str = "UI/Messages/3876/SafeLogoffAlreadyInProgressBody";
pub const CONDITION_WARP: &str = "UI/Inflight/SafeLogoff/ConditionShipInWarp";
pub const CONDITION_MOVEMENT: &str = "UI/Inflight/SafeLogoff/ConditionShipOrbitingOrKeepingAtRange";
pub const CONDITION_PVP: &str = "UI/Inflight/SafeLogoff/ConditionPvpTimer";
pub const CONDITION_PVE: &str = "UI/Inflight/SafeLogoff/ConditionPveTimer";
pub const CONDITION_WEAPONS: &str = "UI/Inflight/SafeLogoff/ConditionWeaponsTimer";
pub const CONDITION_TARGETING: &str = "UI/Inflight/SafeLogoff/ConditionTargetLock";
pub const CONDITION_TARGETED: &str = "UI/Inflight/SafeLogoff/ConditionTargetLocked";
pub const CONDITION_DRONES: &str = "UI/Inflight/SafeLogoff/ConditionDronesConnected";
pub const CONDITION_MODULES: &str = "UI/Inflight/SafeLogoff/ConditionActiveModules";
pub const CONDITION_PROBES: &str = "UI/Inflight/SafeLogoff/ConditionActiveProbes";
pub const CONDITION_CLOAK: &str = "UI/Inflight/SafeLogoff/ConditionCloaked";
pub const CONDITION_FLEET: &str = "UI/Inflight/SafeLogoff/ConditionInFleet";
pub const CONDITION_DOCKING: &str = "UI/Inflight/SafeLogoff/ConditionDocking";
pub const CONDITION_SELF_DESTRUCT: &str = "UI/Inflight/SafeLogoff/ConditionSelfDestruct";
pub const CONDITION_ABYSSAL: &str = "UI/Inflight/SafeLogoff/ConditionAbyssalSpace";
pub const CONDITION_INVULNERABLE: &str = "UI/Inflight/SafeLogoff/ConditionIsInvulnerable";
pub const CONDITION_FIGHTERS: &str = "UI/Inflight/SafeLogoff/ConditionFightersInSpace";
pub const CONDITION_VOID: &str = "UI/Inflight/SafeLogoff/ConditionVoidSpace";
pub const ABORT_MOVEMENT: &str = "UI/Inflight/SafeLogoff/AbortShipMovement";
pub const ABORT_WARP: &str = "UI/Inflight/SafeLogoff/AbortShipWarping";
pub const ABORT_MODULE: &str = "UI/Inflight/SafeLogoff/AbortModuleActivated";
pub const ABORT_PVP: &str = "UI/Inflight/SafeLogoff/AbortPvpTimer";
pub const ABORT_PVE: &str = "UI/Inflight/SafeLogoff/AbortNpcTimer";
pub const ABORT_TARGET: &str = "UI/Inflight/SafeLogoff/AbortShipTargeting";
pub const ABORT_TARGETED: &str = "UI/Inflight/SafeLogoff/AbortShipTargeted";
pub const ABORT_CLOAK: &str = "UI/Inflight/SafeLogoff/AbortLostCloak";
pub const ABORT_DRONES: &str = "UI/Inflight/SafeLogoff/AbortDronesConnected";
pub const ABORT_LAUNCH: &str = "UI/Inflight/SafeLogoff/AbortJettison";
pub const ABORT_FLEET: &str = "UI/Inflight/SafeLogoff/AbortInFleet";
pub const ABORT_SESSION: &str = "UI/Inflight/SafeLogoff/AbortShipNotInSpace";
