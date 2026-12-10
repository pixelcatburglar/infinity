//! Exploration scan, dungeon catalogue, authored gate and hack defender text.
//! Text is server-authored; native gate message names remain in the parent
//! catalogue, matching `menuSvcExtras/movementFunctions.py`.

pub const QA_REQUIRED: &str = "此操作需要 QA 权限。";
pub const SPACE_REQUIRED: &str = "请先选择角色并进入太空。";
pub const INVALID_TARGETS: &str = "扫描目标参数无效。";
pub const GATE_UNAVAILABLE: &str = "此加速轨道目前无法使用。";
pub const GATE_LOCKED: &str = "请先完成当前房间的遭遇，再激活加速轨道。";
pub const HACK_CONTAINER_DEFENDERS_ALIVE: &str = "必须先消灭这个容器的防御无人机，才能再次尝试破解。";

pub const INVALID_CATALOG_FILTER: &str = "地城目录筛选参数无效。";
pub const DUNGEON_NOT_BROWSABLE: &str = "指定地城不存在、没有名称或不符合筛选条件。";

pub fn archetype_label(id: i64) -> String {
    format!("原型 {id}")
}
