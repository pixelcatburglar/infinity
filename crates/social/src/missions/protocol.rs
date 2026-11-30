//! Agent dialogue action and button constants from the client agent service protocol.
pub const BTN_VIEW: i64 = 1;
pub const BTN_REQUEST: i64 = 2;
pub const BTN_ACCEPT: i64 = 3;
pub const BTN_COMPLETE: i64 = 6;
pub const BTN_DECLINE: i64 = 9;
pub const BTN_QUIT: i64 = 11;
// Our action IDs (DoAction's argument).
pub const ACT_REQUEST: i64 = 1;
pub const ACT_VIEW: i64 = 2;
pub const ACT_ACCEPT: i64 = 3;
pub const ACT_DECLINE: i64 = 4;
pub const ACT_COMPLETE: i64 = 5;
pub const ACT_QUIT: i64 = 6;
/// Hand in a talk-to-agent or courier mission another agent gave us.
pub const ACT_DELIVER: i64 = 7;
/// Agent-interaction answers: ACT_OPTION + option index.
pub const ACT_OPTION: i64 = 10;
pub const AGENT_TYPE_BASIC: i64 = 2;
