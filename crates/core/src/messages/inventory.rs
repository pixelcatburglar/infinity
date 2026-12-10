//! Inventory refusals and client catalogue text for unsupported inventory operations.
//! These messages mirror inventorysvc.py, invCache.py and invControllers.py; no
//! database or inventory state is accessed here.

/// Locked direct children of an audit-log secure container cannot be mutated.
pub const ALSC_ITEM_LOCKED: &str = "请先解锁审计日志安全货柜中的物品。";
/// Repackaging or destroying a nonempty audit container would bypass its locks.
pub const ALSC_NOT_EMPTY: &str = "请先清空审计日志安全货柜。";
/// Salted one-way credentials cannot be retrieved.
pub const ALSC_PASSWORD_IRRECOVERABLE: &str = "密码以不可逆哈希安全保存，无法找回。请使用配置权限重设密码。";
/// Item prices are unavailable until the market price source is modelled.
pub const ITEM_PRICES_UNSUPPORTED: &str = "物品价格暂不可用。";
/// Name is outside client limits or contains a control/newline character.
pub const NAME_INVALID: &str = "物品名称无效。";
/// This item type does not support client renaming.
pub const NAME_NOT_RENAMEABLE: &str = "该物品不能改名。";
pub const ITEM_WRONG_LOCATION: &str = "物品不在指定位置。";


/// A bound FitFitting/StripFitting request arrived malformed, on a non-item
/// container, or for a ship outside the caller's station hangar.
pub const FIT_REQUEST_INVALID: &str = "装配请求无效或该舰船不在当前空间站机库。";
