//! Client appConst secure audit-container configuration, actions and roles.
//! Inventory flags come from inventorycommon.const; no runtime policy lives here.
/// Client `inventorycommon/const.py` `flagLocked`.
pub const FLAG_LOCKED: i32 = 63;
/// Client `inventorycommon/const.py` `flagUnlocked`.
pub const FLAG_UNLOCKED: i32 = 64;
/// Client `eve/common/lib/appConst.py` `corpRoleEquipmentConfig`.
pub const ROLE_EQUIPMENT_CONFIG: i64 = 2_199_023_255_552;
/// Client appConst.UE_OWNERID catalogue substitution type.
pub const OWNER_TOKEN: i64 = 2;
/// Client `eve/common/lib/appConst.py` `ALSCPasswordNeededToOpen`.
pub const PASSWORD_OPEN: i32 = 1;
/// Client `eve/common/lib/appConst.py` `ALSCPasswordNeededToLock`.
pub const PASSWORD_LOCK: i32 = 2;
/// Client `eve/common/lib/appConst.py` `ALSCPasswordNeededToUnlock`.
pub const PASSWORD_UNLOCK: i32 = 4;
/// Client `eve/common/lib/appConst.py` `ALSCPasswordNeededToViewAuditLog`.
pub const PASSWORD_LOG: i32 = 8;
/// Client `eve/common/lib/appConst.py` `ALSCLockAddedItems`.
pub const LOCK_ADDED: i32 = 16;
/// Union of the five client `appConst.py` ALSC configuration bits.
pub const CONFIG_MASK: i32 = 31;
/// Client `eve/common/lib/appConst.py` `ALSCActionAssemble`.
pub const ASSEMBLE: i32 = 1;
/// Client `eve/common/lib/appConst.py` `ALSCActionRepackage`.
pub const REPACKAGE: i32 = 2;
/// Client `eve/common/lib/appConst.py` `ALSCActionSetName`.
pub const SET_NAME: i32 = 3;
/// Client `eve/common/lib/appConst.py` `ALSCActionMove`.
pub const MOVE: i32 = 4;
/// Client `eve/common/lib/appConst.py` `ALSCActionSetPassword`.
pub const SET_PASSWORD: i32 = 5;
/// Client `eve/common/lib/appConst.py` `ALSCActionAdd`.
pub const ADD: i32 = 6;
/// Client `eve/common/lib/appConst.py` `ALSCActionLock`.
pub const LOCK: i32 = 7;
/// Client `eve/common/lib/appConst.py` `ALSCActionUnlock`.
pub const UNLOCK: i32 = 8;
/// Client `eve/common/lib/appConst.py` `ALSCActionEnterPassword`.
pub const ENTER_PASSWORD: i32 = 9;
/// Client `eve/common/lib/appConst.py` `ALSCActionConfigure`.
pub const CONFIGURE: i32 = 10;
