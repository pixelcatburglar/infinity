//! Player-visible text for the ordinary `crimewatch` service methods
//! (`eve/client/script/ui/services/crimewatchSvc.py`): the bound
//! `SetSafetyLevel` call and the character lookups it and `GetClientStates`
//! perform. GM `/cwatch` and `/naughty` replies live in `messages::gm`.

/// `SetSafetyLevel` received a non-integer argument, the wrong number of
/// arguments, or a value outside the client's 0..=2 safety enum.
pub const SAFETY_LEVEL_INVALID: &str = "安全等级无效。";
/// The calling character's row is missing or deleted.
pub const CHARACTER_UNAVAILABLE: &str = "当前角色不可用。";
/// The published safety preference is stricter than the action requires.
pub const SAFETY_PREVENTS_ACTION: &str = "当前安全设置不允许执行此操作。";
/// No confirmed safety preference is published for this character.
pub const SAFETY_UNAVAILABLE: &str = "安全设置尚未确认，当前无法执行此操作。";

/// A timer duration was negative, or could not be converted into a deadline.
pub const DURATION_INVALID: &str = "无效的时长。";
/// Duel invitation cannot be delivered or accepted in the current session.
pub const DUEL_UNAVAILABLE: &str = "当前无法发起或接受决斗邀请。";
