//! Player-visible refusals for unavailable crate contents and metadata.
//! Crate definitions and special rewards use startup static data and explicit authored policy.

pub const METADATA_UNAVAILABLE: &str = "该箱子的特殊奖励信息暂不可用。";
pub const OPENING_UNAVAILABLE: &str = "该箱子的奖励尚未配置，无法开启或领取。";
pub const INVALID_SOURCE: &str = "箱子不存在或无法访问。";
