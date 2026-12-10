//! Static sovereignty identifiers shared by loading and command-node actors.
//! Values identify client component types, not tunable campaign policy.

/// SDE Structure Command Node, carrying `entosisCommandNode` (not the beacon type).
pub const TYPE_SOVEREIGNTY_COMMAND_NODE: i32 = 34832;
/// SDE group of Structure Command Node.
pub const GROUP_SOVEREIGNTY_COMMAND_NODE: i32 = 1316;

/// `entosis/ui/IsSameCaptureTeam`: nonpositive teams aggregate all non-defenders.
/// Zero is the canonical aggregate attacking team for owned-Hub campaigns.
pub const ATTACKING_TEAM: i64 = 0;
