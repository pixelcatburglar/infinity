//! Universal-search input refusals for `search.Query` and `search.QuickQuery`.
//! Mirrors `eve/client/script/ui/util/searchUtil.py` request validation.
//! No database or localization data is read; result names come from their owners.

pub const INVALID_ARGUMENTS: &str = "搜索参数无效。";
pub const INVALID_MODE: &str = "搜索匹配方式无效。";
pub const UNKNOWN_GROUP: &str = "不支持此搜索类别。";
