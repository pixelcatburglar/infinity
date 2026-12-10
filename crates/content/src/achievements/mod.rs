//! Immutable verified achievement definitions from the retail ACHV content.
//! Mirrors `generated.py:AchievementData`; the original
//! content remains the sole CDN source. A typed indexed view borrows its strings
//! for policy and gameplay; progress and reward fulfillment live outside content.
//!
//! Generated with flatc 25.2.10:
//! `flatc --rust -o crates/content/src/achievements crates/content/src/achievements/achievement.fbs`

#[allow(dead_code, unused_imports, mismatched_lifetime_syntaxes)]
pub(crate) mod achievement_generated;
mod validate;
mod model;
pub use model::{Id, RootKind, ProgressMode, MethodParameter, Method, Matcher, Parameter,
    RewardPayload, Reward, AchievementMilestone, CategoryMilestone, Achievement, Category};

use anyhow::{ensure, Context, Result};
use achievement_generated as format;

/// A verified immutable view of the content and its precomputed checkpoint.
pub struct Achievements {
    root: format::AchievementData<'static>,
    metadata: CheckpointMetadata,
    projection: model::Projection,
}

pub struct CheckpointMetadata {
    pub version: (u32, u32, u32),
    pub crc: u32,
}

impl Achievements {
    pub fn load(file: crate::retail::CdnFile) -> Result<Self> {
        ensure!(file.data.len() >= 8 && format::achievement_data_buffer_has_identifier(file.data), "invalid achievement identifier");
        let root = format::root_as_achievement_data(file.data).context("invalid achievement FlatBuffer")?;
        validate::validate(root).context("invalid achievement catalogue")?;
        let mut catalogue = Self { root, projection: model::Projection::default(), metadata: CheckpointMetadata { version: file.version, crc: crate::cdn::crc32(file.data) } };
        catalogue.projection = model::Projection::build(catalogue.catalogue())?;
        Ok(catalogue)
    }
    /// Borrow the complete verified tree in its original vector order.
    pub(crate) fn catalogue(&self) -> format::AchievementData<'static> {
        self.root
    }
    pub fn achievement(&self, id: &Id) -> Option<&Achievement> {
        self.projection.achievement_index.get(id).map(|index| &self.projection.achievements[*index])
    }
    pub fn category(&self, id: &Id) -> Option<&Category> {
        self.projection.category_index.get(id).map(|index| &self.projection.categories[*index])
    }
    pub fn method(&self, id: &str) -> Option<&Method> {
        self.projection.method_index.get(id).map(|index| &self.projection.methods[*index])
    }
    pub fn achievements(&self) -> impl Iterator<Item = &Achievement> { self.projection.achievements.iter() }
    pub fn categories(&self) -> impl Iterator<Item = &Category> { self.projection.categories.iter() }
    pub fn methods(&self) -> impl Iterator<Item = &Method> { self.projection.methods.iter() }


    pub fn checkpoint_metadata(&self) -> &CheckpointMetadata {
        &self.metadata
    }
}

#[cfg(test)] mod tests;
