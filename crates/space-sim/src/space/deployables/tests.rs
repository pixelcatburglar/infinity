use super::super::System;

impl System {
    pub(crate) fn retire_deployable(&mut self, item: i64, deployment_id: i64) {
        if self.deployables.by_item.get(&item).is_some_and(|row| row.deployment_id == deployment_id && row.terminal.is_none()) {
            if let Some(row) = self.deployables.by_item.remove(&item) {
                self.end_interdiction(item, &row.generation);
            }
        }
    }
}
