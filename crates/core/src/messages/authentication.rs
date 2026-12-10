//! Connection-local authentication language refusals for GameUI.SetLanguage.
//! These server-authored texts use the shared CustomNotify error catalogue;
//! they read no database and do not implement authentication or localization.
pub const AUTH: &str = "请先登录后再设置会话语言。";
pub const INVALID: &str = "语言代码必须是2至8个ASCII英文字母，且不能包含其他参数。";
