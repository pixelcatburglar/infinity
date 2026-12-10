//! Raw dynamic-item inputs retained by a fit across character rebuilds.
//! The shared dynamic-item formula supplies bases; the evaluator still applies
//! normal dogma modifiers. Game metadata loads only at cold item boundaries,
//! never during character expiry or attribute evaluation. Independent condition
//! overrides are not mutation-owned and are preserved.
use super::Fit;
use infinity_dogma::Key;
use infinity_storage::dao::dynamic_items::{self, MutationMetadata};
use infinity_service::call::{db_err, CallError};
use std::collections::HashMap;
use std::sync::Arc;

pub(super) type Inputs = HashMap<Key, Arc<MutationMetadata>>;

impl Fit {
    pub(super) async fn load_dynamic_items(
        &mut self, db: &(impl infinity_storage::Executor + ?Sized), items: &[(Key, i64)],
    ) -> Result<(), CallError> {
        let ids: Vec<_> = items.iter().map(|&(_, id)| id).collect();
        if ids.is_empty() { return Ok(()); }
        for metadata in dynamic_items::for_items(db, &ids).await.map_err(db_err)? {
            if let Some(&(key, _)) = items.iter().find(|&&(_, id)| id == metadata.item_id) {
                self.dynamic_items.insert(key, Arc::new(metadata));
            }
        }
        self.rebuild_dynamic_items();
        Ok(())
    }

    pub(super) fn rebuild_dynamic_items(&mut self) {
        for (&key, metadata) in &self.dynamic_items {
            let values = crate::services::dynamic_items::effective::effective_attributes(
                &self.dogma.sde, metadata, |skill| self.dogma.nodes().get(&Key::Skill(skill)).and_then(|node| node.level).unwrap_or(0));
            self.dogma.edit_node(&key, |node| {
                for (attribute, value) in values {
                    match node.overrides.binary_search_by_key(&attribute, |entry| entry.0) {
                        Ok(index) => node.overrides[index].1 = value,
                        Err(index) => node.overrides.insert(index, (attribute, value)),
                    }
                }
            });
        }
        infinity_core::poison::lock_or_exit(self.dogma.memo.get_mut()).clear();
    }
}
