//! Server-authored self-destruct refusals for menuFunctions.py.
//! The actor publishes the slim FILETIME and uses the shared client message
//! catalogue for gameui.OnRemoteMessage. No persistent data is used here.
pub const INVALID_REQUEST: &str = "自毁请求无效。";
pub const NOT_CURRENT_SHIP: &str = "只能自毁本人当前在太空中驾驶的舰船。";
pub const ALREADY_COUNTING: &str = "舰船已在自毁倒计时中。";
pub const NOT_COUNTING: &str = "舰船没有正在进行的自毁倒计时。";
pub const UNAVAILABLE: &str = "舰船正在转移或毁损，无法自毁。";
