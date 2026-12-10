//! Player-visible skyhook refusals shared by gateway and space operations.
//! Text is original server content; protocol identifiers remain with their callers.
pub const REFUSED: &str = "无法操作此天钩，请确认权限、距离及当前状态。";
pub const NOT_FOUND: &str = "未找到此天钩。";
pub const REAGENT_DEACTIVATION: &str = "反应物天钩无法主动停用。";
pub const PI_UNAVAILABLE: &str = "行星进出口尚未开放，未移动物品或扣除费用。";
pub const INVALID_REAGENTS: &str = "反应物数量、类型或生产时间无效。";
