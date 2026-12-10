//! Corporation project admission limits and canonical-draft replay window.
//! Project content and payout policy belong to retained authored content, not configuration.
use serde::Deserialize;
#[derive(Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ProjectsConfig {
    /// Server operational capacity for concurrent projects in one corporation.
    pub capacity: u32,
    /// Server approved replay window for identical caller/application/canonical drafts.
    pub create_dedup_secs: i64,
}
impl Default for ProjectsConfig {
    fn default() -> Self { Self { capacity: 100, create_dedup_secs: 30 } }
}
impl ProjectsConfig {
    pub fn validate(&self) -> anyhow::Result<()> {
        anyhow::ensure!(self.capacity>0, "projects.capacity must be positive");
        anyhow::ensure!(self.create_dedup_secs>0, "projects.create_dedup_secs must be positive");
        super::duration("projects.create_dedup_secs",self.create_dedup_secs,infinity_core::consts::FILETIME_SECOND,true)
    }
}
