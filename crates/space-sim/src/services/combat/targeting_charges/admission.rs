//! Captured external charge ancestry used to acquire physical hull locks.
//! These facts only bound admission; existing custody and SQL checks remain authoritative.
use super::*;

#[derive(Clone)]
pub(super) struct Boundary {
    pub lineages: Vec<(i64, Vec<infinity_storage::dao::items::deliveries::Ancestor>)>,
    pub ships: Vec<i64>,
}

impl Boundary {
    pub async fn capture(db: &Db, sde: &infinity_sde::Sde, ship: i64, mut locations: Vec<i64>) -> Result<Self, CallError> {
        locations.sort_unstable();
        locations.dedup();
        let mut ships = vec![ship];
        let mut lineages = Vec::with_capacity(locations.len());
        for location in locations {
            let ancestry = infinity_storage::dao::items::deliveries::ancestry(db, location).await.map_err(db_err)?;
            ships.extend(ancestry.iter().filter(|row| sde.types.get(row.type_id)
                .is_some_and(|kind| kind.category_id == Some(infinity_core::consts::CATEGORY_SHIP)))
                .map(|row| row.item_id));
            lineages.push((location, ancestry));
        }
        ships.sort_unstable();
        ships.dedup();
        Ok(Self { lineages, ships })
    }

    pub async fn revalidate(&self, ex: &(impl Executor + ?Sized)) -> Result<(), CallError> {
        for (location, ancestry) in &self.lineages {
            if infinity_storage::dao::items::deliveries::ancestry(ex, *location).await.map_err(db_err)? != *ancestry {
                return Err(notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION));
            }
        }
        Ok(())
    }
}

pub(super) fn local_source(ship: i64, owner: i64, row: &infinity_storage::dao::items::pending_reloads::PendingReload) -> bool {
    row.source_location_id == ship && row.owner_id == owner
        && matches!(row.source_flag, FLAG_CARGO | FLAG_SPECIALIZED_AMMO_HOLD)
}
