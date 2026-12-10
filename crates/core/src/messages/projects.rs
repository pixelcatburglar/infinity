//! Corporation project player-visible refusals and delivery-hangar presentation.
//! The public goal APIs use status codes; inventory adapters use these Chinese notifications.
//! No client-localized text or runtime state is stored here.
pub const HANGAR_NAME: &str = "军团项目交付仓库";
pub const INVALID: &str = "军团项目请求无效。";
pub const FORBIDDEN: &str = "你没有执行此军团项目操作的权限。";
pub const NOT_FOUND: &str = "未找到可访问的军团项目。";
pub const CONFLICT: &str = "军团项目状态已改变，请重试。";
pub const CAPACITY: &str = "军团的进行中项目数量已达上限。";
pub const INSUFFICIENT_FUNDS: &str = "所选军团钱包分部的余额不足。";
pub const UNAVAILABLE: &str = "军团项目的保留内容策略当前不可用。";
