//! Title checkpoint for `provider.py:parse_response`.
//! Metadata comes from the verified startup catalogue of the same CDN bytes;
//! ownership and assignment are handled by the adjacent gateway adapters.
use anyhow::Result;
use prost_reflect::DynamicMessage;
use super::super::{context::HandlerContext, content::checkpoint_from_metadata};

pub(in crate::gateway) fn handle(ctx: &HandlerContext<'_>, name: &str) -> Result<DynamicMessage> {
    let metadata = ctx.sde.character_titles.checkpoint_metadata();
    checkpoint_from_metadata(ctx, name, "titles", metadata.version, metadata.crc)
}
