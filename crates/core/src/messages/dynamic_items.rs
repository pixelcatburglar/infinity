//! Dynamic mutation, fusion, renewal and erasure refusals.
//! Client mirrors are `dynamicItemSvc.py` and mutation dialogs; no data is read.
//! Inventory transactions and mutation formulas belong to runtime services.
pub const INVALID_ARGUMENT: &str = "物品参数无效。";
pub const NOT_FOUND: &str = "未找到突变物品信息。";
pub const INVALID_ITEMS: &str = "物品不存在、数量不足或不属于你。";
pub const INCOMPATIBLE: &str = "突变质体与该物品不兼容。";
pub const DAMAGED: &str = "受损物品不能突变，请先修理。";
pub const INACCESSIBLE: &str = "物品不在可访问的本地库存中，或位于不允许的舱位。";
pub const DEPLOYED: &str = "已部署在太空中的物品不能突变。";
pub const OFFICE: &str = "无法使用此军团办公室或没有取用权限。";
pub const RESERVED: &str = "交易预留或正在制造任务中使用的物品不能突变。";
pub const CHANGED: &str = "物品已发生变化，请重试。";
pub const INVALID_DATA: &str = "无法生成此物品的属性。";
pub const DOCKED_REQUIRED: &str = "请先停靠空间站再续用突变物品。";
pub const ALREADY_ACTIVE: &str = "该物品的突变属性仍然有效，无需续用。";
