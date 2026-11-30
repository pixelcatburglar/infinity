//! Dogma modifier operation IDs from client dogma/const.py and SDE modifiers.
//! These are identifiers only; evaluation, stacking and runtime state belong to
//! callers. No database or service implementation is involved.

/// SDE dogma modifier operation: PreAssign.
pub const OP_PRE_ASSIGN: i32 = -1;
/// SDE dogma modifier operation: PreMul.
pub const OP_PRE_MUL: i32 = 0;
/// SDE dogma modifier operation: PreDiv.
pub const OP_PRE_DIV: i32 = 1;
/// SDE dogma modifier operation: ModAdd.
pub const OP_MOD_ADD: i32 = 2;
/// SDE dogma modifier operation: ModSub.
pub const OP_MOD_SUB: i32 = 3;
/// SDE dogma modifier operation: PostMul.
pub const OP_POST_MUL: i32 = 4;
/// SDE dogma modifier operation: PostDiv.
pub const OP_POST_DIV: i32 = 5;
/// SDE dogma modifier operation: PostPercent.
pub const OP_POST_PERCENT: i32 = 6;
/// SDE dogma modifier operation: PostAssign.
pub const OP_POST_ASSIGN: i32 = 7;
/// Dogma PostPercentUnNerfed, evaluated after PostPercent.
pub const OP_POST_PERCENT_UNNERFED: i32 = 8;
