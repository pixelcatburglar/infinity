//! Server-authored chat refusal messages for RPC and XMPP clients.
pub const FORBIDDEN: &str = "你没有权限执行此聊天频道操作。";
pub const INVALID: &str = "聊天频道或角色无效。";
pub const NAME_TAKEN: &str = "该聊天频道名称已被使用。";
pub const RESTRICTION_ABSENT: &str = "该角色当前没有对应的禁言或封禁。";
pub const POKE_ABSENT: &str = "该角色当前不在线或不在此聊天频道中。";
