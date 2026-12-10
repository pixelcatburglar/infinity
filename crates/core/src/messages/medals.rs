//! Corporation decoration validation and confirmation messages.
//! Dialog identifiers mirror the installed client dialog catalogue; text is server-authored.
//! Persistence and transport notifications are owned by the medal service.
pub const INVALID: &str = "勋章参数无效。";
pub const DENIED: &str = "你没有创建或授予此军团勋章及支取所选钱包分部的权限。";
pub const NOT_FOUND: &str = "找不到该勋章。";
pub const INVALID_RECIPIENT: &str = "授勋对象必须是不重复的本军团成员。";
pub const NOT_RECEIVED: &str = "你只能修改自己已获得勋章的可见性。";
