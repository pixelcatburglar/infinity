//! Analyzer target authority and terminal completion, shared by win and quit retries.
//! Site targets use the retained dungeon attempt token; Hub targets retain the
//! activation ownership epoch and expose only installed type/power state through
//! the existing sovereignty query. Games are transient and never survive restart.

use super::*;

#[derive(Clone, Copy)]
pub(super) enum Target {
    Site { container: i64, attempt_token: i64 },
    Hub { hub: i64, ownership_epoch: i64 },
}

impl Target {
    pub(super) fn item(self) -> i64 {
        match self { Self::Site { container, .. } => container, Self::Hub { hub, .. } => hub }
    }

    pub(super) async fn begin(&mut self, db: &Db, world: &Arc<World>, character: i64) -> Result<(), CallError> {
        if let Self::Site { container, attempt_token } = self {
            *attempt_token = super::super::exploration::dungeons::hacking::begin(db, world, *container, character).await?;
        }
        Ok(())
    }

    pub(super) async fn failed(self, db: &Db, world: &Arc<World>, character: i64) -> Result<bool, CallError> {
        match self {
            Self::Site { container, attempt_token } => super::super::exploration::dungeons::hacking::failed(db, world, container, character, attempt_token).await,
            Self::Hub { .. } => Ok(false),
        }
    }

    pub(super) async fn complete(self, c: &mut Client, character: i64) -> Result<(), CallError> {
        match self {
            Self::Site { container, .. } => {
                let context = super::super::exploration::fact_context(c, infinity_service::facts::FactOrigin::Natural);
                super::super::exploration::container_hacked(&c.db, &c.world, container, character, context).await?;
            }
            Self::Hub { hub, ownership_epoch } => {
                let upgrades = super::super::sov_upgrades::queries::read_installed_for_recon(&c.db, hub, ownership_epoch).await?;
                let notification = Notification::DirectClient {
                    event: "OnSovHubHacked".into(),
                    args: vec![Value::Int(hub), Value::List(upgrades.into_iter().map(|upgrade| {
                        infinity_service::values::keyval([
                            ("typeID", Value::Int(upgrade.type_id.into())),
                            ("powerState", Value::Int(upgrade.power_state.into())),
                        ])
                    }).collect())],
                };
                let world = c.world.clone();
                notification.dispatch(&world, Some(c))?;
            }
        }
        Ok(())
    }
}

pub(super) struct Admission { pub target: Target, pub tier: i64, pub relic: bool }
impl Admission {
    pub(super) async fn resolve(db: &Db, world: &Arc<World>, system: i64, item: i64, skill: Option<i32>) -> Result<Self, CallError> {
        if let Some(site) = super::super::exploration::hack_target(item) {
            if site.hacked { return Err(notify_error(messages::HACK_CONTAINER_ALREADY_HACKED)); }
            let needed = if site.relic { SKILL_ARCHAEOLOGY } else { SKILL_HACKING };
            if skill != Some(needed) {
                return Err(notify_error(if site.relic { messages::RELIC_CONTAINER_REQUIRES_RELIC_ANALYZER } else { messages::DATA_CONTAINER_REQUIRES_DATA_ANALYZER }));
            }
            return Ok(Self { target: Target::Site { container: item, attempt_token: 0 }, tier: site.tier, relic: site.relic });
        }
        let type_id = world.with(system, move |s| s.ball(item).map(|ball| ball.type_id)).await.flatten();
        let policy = crate::lua::content_policy("sovereignty")?;
        if let Some(tier) = type_id.and_then(|type_id| policy.recon_tier(type_id, skill)) {
            let hub = infinity_storage::dao::sovereignty::structures::snapshots(db, Some(system), None).await.map_err(db_err)?
                .into_iter().find(|hub| hub.structure.item_id == item && Some(hub.type_id) == type_id);
            if let Some(hub) = hub {
                return Ok(Self { target: Target::Hub { hub: item, ownership_epoch: hub.system.ownership_epoch }, tier, relic: skill == Some(SKILL_ARCHAEOLOGY) });
            }
        }
        Err(notify_error(messages::ANALYZER_TARGET_MUST_BE_DATA_OR_RELIC))
    }
}
