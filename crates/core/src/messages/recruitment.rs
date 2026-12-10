//! Recruitment refusals for the corporation recruitment editor.
//! Text is server-authored; client labels and catalogue assets remain client-owned.
pub const INVALID: &str = "招募广告参数无效，请检查标题、正文、标签、时段和有效期。";
pub const AUTHORITY: &str = "只有本军团的首席执行官、董事或人事经理可以管理招募广告。";
pub const LIMIT: &str = "军团最多只能保留三条招募广告，请先删除不再需要的广告。";
pub const RECRUITERS: &str = "招聘联系人必须是本军团的现任成员，且不能重复。";
pub const MISSING: &str = "该招募广告不存在或不属于本军团。";
