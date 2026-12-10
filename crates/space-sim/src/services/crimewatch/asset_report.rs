//! Frozen driverless combat reports carried by the deployable terminal job.
//! Uses the canonical killmail builder and game.killmails; no ship-loss awards,
//! insurance, capsule, killmarks or natural-expiry reporting run here.
use super::*;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Report {
    corporation: i64,
    attackers: Vec<(i64, Contribution)>,
    final_character: Option<i64>,
    final_ship_type: Option<i32>,
    final_weapon_type: Option<i32>,
}

impl Report {
    pub(crate) fn capture(snapshot: &crate::space::combat::FirstLethalSnapshot) -> Self {
        Self {
            corporation: snapshot.corp_id,
            attackers: loss_attackers(&snapshot.contributions, snapshot.lethal_at),
            final_character: snapshot.source.attacker_id,
            final_ship_type: snapshot.source.source_ship_type,
            final_weapon_type: snapshot.source.weapon_type_id,
        }
    }

    pub(crate) async fn write_in<X: Send>(
        &self, ex: &(impl Executor + ?Sized), outbox: &mut Outbox<X>, sde: &infinity_sde::Sde,
        system: i64, owner: i64, item: i64, type_id: i32, items: &Lost, occurred_at: i64,
    ) -> Result<i64, CallError> {
        let source = crate::services::combat::damage::DamageSource {
            attacker_id: self.final_character, source_ship_type: self.final_ship_type,
            weapon_type_id: self.final_weapon_type, ..Default::default()
        };
        let mut attackers = self.attackers.clone();
        Ok(write_killmail(ex, outbox, &sde.prices, system, owner, self.corporation, type_id,
            items, &mut attackers, occurred_at, Some(item), &source, &[], 0.0, true).await?.0)
    }
}
