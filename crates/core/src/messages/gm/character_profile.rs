//! GM character rename and paperdoll authorization messages.
//! The slash service uses these for grants persisted in game.characters.
//! No client localization catalogue or entitlement store is implemented here.

pub const GM_HELP_GRANTRENAME: &str = "/grantrename [me|角色ID|\"完整角色名\"] — 授予一次角色改名机会";
pub const GM_GRANTRENAME_USAGE: &str = "用法：/grantrename [me|角色ID|\"完整角色名\"]";
pub const GM_HELP_GRANTRECUSTOMIZE: &str = "/grantrecustomize [me|角色ID|\"完整角色名\"] [1|3] — 授予角色外观重塑权限";
pub const GM_GRANTRECUSTOMIZE_USAGE: &str = "用法：/grantrecustomize [me|角色ID|\"完整角色名\"] [1|3]";
pub fn gm_grant_rename(character: i64, chances: i64) -> String {
    format!("角色 {character}：已授予一次改名机会，剩余 {chances} 次。")
}
pub fn gm_grant_recustomize(character: i64, state: i32) -> String {
    format!("角色 {character}：已授予外观重塑权限，状态为 {state}。")
}
