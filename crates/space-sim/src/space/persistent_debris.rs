//! Current persistent debris and positioned loot-container scene projection.
//! Durable items, loss lifecycle metadata where present, and CW2 rights remain
//! authoritative; expired loss roots are never recreated from a kill report.
//! This projection does not load cold systems or generate loot.
use super::World;

impl World {
    /// One projection for immediate publication and cold restoration. Biomass
    /// is a public physical item, not a loot container or salvage target.
    pub(super) async fn persistent_debris_ball(&self, root: &infinity_storage::dao::items::loot_rights::PositionedRoot,
        meta: Option<&infinity_storage::dao::items::persistent_debris::DebrisMeta>) -> anyhow::Result<super::Ball> {
        use infinity_storage::dao::items::persistent_debris::DebrisKind;
        let ty = self.sde.types.get(root.type_id).ok_or_else(|| anyhow::anyhow!("debris type missing"))?;
        let corpse = ty.group_id == Some(infinity_core::consts::GROUP_BIOMASS);
        let radius = ty.radius.unwrap_or(f64::from(crate::services::combat::groups_health::wreck::DEBRIS_DEFAULT_RADIUS)) as f32;
        let corp = infinity_storage::dao::characters::members::organization(&self.db, root.owner_id).await?
            .map(|org| org.corporation_id).unwrap_or(root.owner_id);
        let source = meta.filter(|meta| meta.kind == DebrisKind::Wreck).map(|meta| meta.source_ship_id);
        let mut ball = crate::services::combat::groups_health::wreck::debris_ball(root.item_id, root.type_id,
            root.owner_id, corp, root.pos, radius, source, root.empty, infinity_core::time::now_ms());
        if corpse {
            ball.slim.clear();
            ball.slim.push(("isCorpse", marshal::Value::Bool(true)));
            if let Some(name) = infinity_storage::dao::characters::social::locations(&self.db, &[root.item_id]).await?
                .pop().and_then(|row| row.name) {
                ball.slim.push(("name", marshal::Value::unicode(name)));
            }
        } else if let Some(stored) = &root.rights {
            ball.slim.push(("lootRights", crate::services::crimewatch::loot::rights_value(&stored.rights)));
        }
        Ok(ball)
    }

    pub(crate) async fn converge_loss_debris(&self, source: i64) -> anyhow::Result<()> {
        if let Some(meta) = infinity_storage::dao::items::persistent_debris::by_source(&self.db, source).await? {
            self.publish_persistent_debris(meta.root).await?;
        }
        Ok(())
    }

    pub(crate) async fn publish_persistent_debris(&self, root_id: i64) -> anyhow::Result<()> {
        let meta = infinity_storage::dao::items::persistent_debris::get(&self.db, root_id).await?;
        if meta.as_ref().is_some_and(|meta| meta.expires_at <= infinity_core::time::filetime_now()) { return Ok(()); }
        let Some(root) = infinity_storage::dao::items::loot_rights::root(&self.db, root_id).await? else { return Ok(()) };
        if self.sde.map.system(root.location_id).is_none() { return Ok(()); }
        let ball = self.persistent_debris_ball(&root, meta.as_ref()).await?;
        let system = root.location_id;
        let position = root.pos;
        let empty = root.empty;
        let corpse = meta.as_ref().is_some_and(|meta| meta.kind == infinity_storage::dao::items::persistent_debris::DebrisKind::Corpse);
        self.with(system, move |s| {
            if !s.contains(root_id) {
                s.add_ship(ball);
                s.register_persistent_position(root_id, position);
            } else if !corpse && s.ball(root_id).is_some_and(|current| current.slim.iter()
                .find(|(key, _)| *key == "isEmpty").is_none_or(|(_, value)| *value != marshal::Value::Bool(empty))) {
                s.publish_is_empty(root_id, empty);
            }
        }).await;
        Ok(())
    }
}
