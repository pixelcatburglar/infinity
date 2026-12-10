//! Player refusals and client error keys for access-group operations.
/// Group is missing.
pub const MISSING: &str = "访问组不存在。";
/// Caller lacks the required access.
pub const DENIED: &str = "你没有权限执行此操作。";
/// Invalid group arguments.
pub const INVALID: &str = "访问组参数无效。";
/// Corporation groups derive immutable membership from the current roster.
pub const CORP_OWNED: &str = "军团默认访问组由当前成员和职务决定，不能直接修改。";
// ownergroups/ownergroupsUIUtil.py failure keys.
pub const ILLEGAL_MEMBER: &str = "IllegalMemberID";
pub const MANAGER_ADD: &str = "ManagersCanNotAddAdminsOrManagers";
pub const CHARACTER_REQUIRED: &str = "AdminsAndManagersMustBeCharacters";
pub const MANAGER_UPDATE: &str = "NotAllowedToUpdateAdminOrManager";
pub const PROMOTION: &str = "NotAllowedToPromoteToAdmin";
pub const LAST_ADMIN: &str = "IsTheLastAdmin";
