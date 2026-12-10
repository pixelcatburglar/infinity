//! Character biography, notebook, rename and appearance refusals.
//! Used by charMgr, characterRenameMgr and paperDollServer client flows.
//! Text has no database source; localization and entitlement sales are unsupported.

pub const INVALID_PROFILE_INPUT: &str = "人物资料参数无效。";
pub const BIO_TOO_LONG: &str = "人物简介不能超过2500个字符。";
pub const INVALID_NOTE: &str = "记事本参数无效。";
pub const NOTE_NOT_FOUND: &str = "找不到该笔记，或你无权访问。";
pub const CHARACTER_NOT_OWNED: &str = "未选择有效的所属角色。";
pub const RENAME_DISABLED: &str = "角色改名功能尚未开放。";
pub const RENAME_UNAVAILABLE: &str = "当前角色没有可用的改名机会。";
pub const INVALID_CHARACTER: &str = "当前角色不可用。";
pub const RECUSTOMIZATION_UNAVAILABLE: &str = "当前角色不允许此项外观修改。";
pub const RECUSTOMIZATION_INVALID: &str = "无效的角色外观修改请求。";
