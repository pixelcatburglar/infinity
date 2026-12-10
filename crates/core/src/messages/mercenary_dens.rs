//! Mercenary-den refusals and registration catalogue keys.
//! Catalogue keys mirror `sovereignty/mercenaryden/common/errors.py`; text is
//! original server content shared by the owner gateway and space operations.
pub const REFUSED: &str = "无法操作此佣兵巢穴，请确认权限及当前状态。";
pub const NOT_FOUND: &str = "未找到此佣兵巢穴。";
pub const EXTRACTION_REFUSED: &str = "无法提取信息形态，请确认归属、距离、货舱空间及护盾状态。";
pub const REGISTRATION_SUCCESS: &str = "MercenaryDen_DeploymentSuccessful";
pub const REGISTRATION_INVALID: &str = "MercenaryDen_DeploymentFailed";
pub const SKILL_LIMITS: &str = "MercenaryDen_DeploymentFailed_SkillLimits";
pub const SKYHOOK_OCCUPIED: &str = "MercenaryDen_DeploymentFailed_SkyhookAlreadyOccupied";
pub const SKYHOOK_NOT_FOUND: &str = "MercenaryDen_DeploymentFailed_RequiresNearbySkyhook";
pub const SKYHOOK_OFFLINE: &str = "MercenaryDen_DeploymentFailed_RequiresOnlineSkyhook";
pub const PLANET_UNSUPPORTED: &str = "MercenaryDen_DeploymentFailed_MustBeTemperatePlanet";
pub const MAXIMUM_REACHED: &str = "MercenaryDen_DeploymentFailed_MaximumDensReached";
