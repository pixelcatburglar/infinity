//! Checked character-title definitions from the original TITL CDN bytes.
//! The captured format has the same TitleData vector and UUID/name slots read
//! by `title/repository/flatbuffer/repository.py`; newer client bindings label
//! their format CHTI. Ownership and equipment are gameplay state, not content.
mod format;

use std::collections::BTreeMap;
use anyhow::{ensure, Context, Result};
use crate::{achievements::CheckpointMetadata, uuid_text::{self, Case}};

pub type TitleId = [u8; infinity_core::consts::UUID_LEN];

pub struct Titles {
    names: BTreeMap<TitleId, &'static str>,
    metadata: CheckpointMetadata,
}
impl Titles {
    pub fn load(file: crate::retail::CdnFile) -> Result<Self> {
        ensure!(file.data.len() >= 8 && flatbuffers::buffer_has_identifier(file.data, "TITL", false), "invalid title identifier");
        let root = flatbuffers::root::<format::TitleData<'_>>(file.data).context("invalid title FlatBuffer")?;
        let titles = root.titles().context("missing title vector")?;
        let mut names = BTreeMap::new();
        for title in titles {
            let id = uuid_text::parse(title.id().context("missing title id")?, Case::Either).context("invalid title UUID")?;
            let name = title.name().context("missing localized title name")?;
            ensure!(!name.is_empty(), "empty localized title name");
            ensure!(names.insert(id, name).is_none(), "duplicate title UUID");
        }
        Ok(Self { names, metadata: CheckpointMetadata { version: file.version, crc: crate::cdn::crc32(file.data) } })
    }
    pub fn contains(&self, id: &TitleId) -> bool { self.names.contains_key(id) }
    pub fn iter(&self) -> impl Iterator<Item = (&TitleId, &&'static str)> { self.names.iter() }
    pub fn checkpoint_metadata(&self) -> &CheckpointMetadata { &self.metadata }
}

#[cfg(test)] mod tests;
