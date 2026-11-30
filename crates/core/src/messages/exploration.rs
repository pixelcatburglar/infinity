//! Refusals for exploration scans and authored dungeon gates.
//! Text is server-authored; native gate message names remain in the parent
//! catalogue, matching `menuSvcExtras/movementFunctions.py`.

pub const QA_REQUIRED: &str = "此操作需要 QA 权限。";
pub const SPACE_REQUIRED: &str = "请先选择角色并进入太空。";
pub const INVALID_TARGETS: &str = "扫描目标参数无效。";
pub const GATE_UNAVAILABLE: &str = "此加速轨道目前无法使用。";
pub const GATE_LOCKED: &str = "请先完成当前房间的遭遇，再激活加速轨道。";
