//! Soul-bound item refusals for the client inventory and unbinding services.
//! Server-authored text only; no data access or localization catalogue is added.

pub const INVALID_REQUEST: &str = "解绑请求无效。";
pub const UNAVAILABLE: &str = "物品不在可操作的当前库存中，或正被其他操作占用。";
pub const NOT_BOUND: &str = "物品未绑定到当前角色。";
pub const MATERIALS: &str = "解绑材料不足或不可用。";
pub const TRANSFER_FORBIDDEN: &str = "灵魂绑定物品不能转移给其他所有者。";
pub const INDUSTRY_FORBIDDEN: &str = "当前工业设置或所有权不允许使用该灵魂绑定物品。";
