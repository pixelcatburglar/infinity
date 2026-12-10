//! Player-facing corporation friendly-fire refusals.
//! Used by corporation home and public settings reads; no persistence or protocol state.
pub const INVALID_CORPORATION: &str = "该军团不存在。";
pub const DIRECTOR_REQUIRED: &str = "只有本军团当前的首席执行官或总监可以更改友军伤害设置。";
pub const CHANGE_PENDING: &str = "友军伤害设置已有待生效的变更，请等待其生效。";
