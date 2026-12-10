//! Achievement checkpoint for AchievementDefinitionsProvider.
//! Uses the verified immutable catalogue and its original CDN bytes. State
//! reads synchronize the same catalogue version through CheckVersionNotice.
use anyhow::Result;
use prost_reflect::DynamicMessage;
use super::super::{context::HandlerContext, content::checkpoint_from_metadata};

pub(in crate::gateway) fn handle(ctx: &HandlerContext<'_>, name: &str) -> Result<DynamicMessage> {
    let metadata = ctx.sde.achievements.checkpoint_metadata();
    checkpoint_from_metadata(ctx, name, "achievements", metadata.version, metadata.crc)
}

#[cfg(all(test, feature = "tests-gateway"))] mod tests;
