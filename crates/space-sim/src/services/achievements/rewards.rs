//! Atomic fulfillment of one earned achievement or category milestone bundle.
//! Mirrors achievement_system's reward request messenger; earned payloads and
//! permanent claims live in game.achievement_* rather than the current catalogue.
//! Wallets, free SP, title ownership and hangar items use their existing owners.
//! Items go to the character's current ordinary NPC station, otherwise its valid
//! home station. There is no partial selection, automatic title equip or clawback.
use infinity_core::{consts::{FLAG_HANGAR, IX_LOCATION_ID, MAX_STACK_QUANTITY}, isk::IskAmount};
use infinity_economy::{market, wallets};
use infinity_service::{identity::Identity, items};
use infinity_storage::{dao::{achievements as dao, characters::{attributes, social}, items::{loading::ItemQuery, transfers}}, Executor};
use marshal::Value;

use crate::{db::{Db, outbox::{dispatch_world, Outbox}}, services::character_titles, space::World};
use super::{Error, RewardSource};

/// The gateway binds the character and canonicalizes the client's category-source
/// quirk. Every reward in the frozen bundle commits with its permanent claim.
pub(crate) async fn claim(db: &Db, world: &World, identity: &Identity, source: RewardSource) -> Result<(), Error> {
    if identity.char_id <= 0 { return Err(Error::Forbidden); }
    let character = identity.char_id;
    let sde = std::sync::Arc::clone(world.sde());
    let at = infinity_core::time::filetime_now();
    // Match economy and title publication ordering before borrowing a connection.
    let _economy = market::lock().await;
    let _publication = world.notice_hub().title_publication(character).await;
    db.transaction(
        move |tx, outbox: &mut Outbox| {
            let sde = sde.clone();
            Box::pin(async move {
                dao::lock(tx, character).await?;
                let (kind, id, milestone) = source.parts();
                let mut rewards = dao::rewards(tx, character, kind, id, milestone).await?;
                if rewards.is_empty() {
                    let defined = match source {
                        RewardSource::Achievement { .. } => sde.achievements.achievement(id)
                            .is_some_and(|entry| entry.milestones.iter().any(|entry| entry.id == *milestone)),
                        RewardSource::Category { .. } => sde.achievements.category(id)
                            .is_some_and(|entry| entry.milestones.iter().any(|entry| entry.id == *milestone)),
                    };
                    return Err(if defined { Error::Conflict } else { Error::NotFound });
                }
                // Claimed snapshots survive resets. A source is never paid twice,
                // including through the client's alternative category spelling.
                if rewards.iter().any(|reward| reward.claimed) { return Err(Error::AlreadyClaimed); }
                rewards.sort_unstable_by_key(|reward| reward.id);
                let station = if rewards.iter().any(|reward| matches!(reward.payload, dao::RewardPayload::Item { .. })) {
                    match transfers::docked(tx, character).await?.filter(|station| sde.map.station(*station).is_some()) {
                        Some(station) => Some(station),
                        None => Some(social::home_station_id(tx, character).await?
                            .filter(|station| sde.map.station(*station).is_some()).ok_or(Error::Conflict)?),
                    }
                } else { None };
                for reward in rewards {
                    let delivery = deliver(tx, outbox, &sde, character, &reward.payload, station, at).await?;
                    if !dao::claim(tx, character, kind, id, milestone, &reward.id, at, &delivery).await? {
                        return Err(Error::AlreadyClaimed);
                    }
                }
                Ok(())
            })
        },
        |value, outbox| async move { dispatch_world(value, outbox, world).map_err(Error::from) },
    ).await
}

async fn deliver(tx: &(impl Executor + ?Sized), outbox: &mut Outbox, sde: &infinity_sde::Sde, character: i64, payload: &dao::RewardPayload, station: Option<i64>, at: i64) -> Result<String, Error> {
    let mut delivery = serde_json::json!({"payload": payload});
    match payload {
        dao::RewardPayload::Isk(amount) => {
            let amount = IskAmount::from_whole_isk(i128::from(*amount)).ok_or(Error::Conflict)?;
            wallets::credit(tx, outbox, character, amount).await.map_err(Error::from)?;
        }
        dao::RewardPayload::Sp(amount) => {
            let points = i64::try_from(*amount).map_err(|_| Error::Conflict)?;
            let balance = attributes::grant_free_points(tx, character, points).await?.ok_or(Error::Conflict)?;
            outbox.notify_pilot(character, "OnFreeSkillPointsChanged", vec![Value::Int(balance)]);
        }
        dao::RewardPayload::Title(title) => {
            character_titles::grant_in(tx, outbox, sde, character, title, at).await.map_err(|error| match error {
                character_titles::Error::Database(error) => Error::Database(error),
                character_titles::Error::Internal(error) => Error::Internal(error),
                _ => Error::Conflict,
            })?;
        }
        dao::RewardPayload::Item { type_id, quantity } => {
            let type_id = i32::try_from(*type_id).map_err(|_| Error::Conflict)?;
            let mut remaining = *quantity;
            if remaining == 0 || sde.types.get(type_id).is_none() { return Err(Error::Conflict); }
            let station = station.ok_or(Error::Conflict)?;
            let mut item_ids = Vec::new();
            while remaining > 0 {
                let quantity = remaining.min(MAX_STACK_QUANTITY as u64) as i64;
                let item_id = transfers::insert(tx, type_id, character, station, FLAG_HANGAR, quantity).await?;
                let item = items::load_items(tx, sde, ItemQuery::Id(item_id)).await?.into_iter().next()
                    .ok_or_else(|| Error::Internal(anyhow::anyhow!("created achievement reward item is missing")))?;
                items::notify_owner_item_change(outbox, &item, character, [(IX_LOCATION_ID, Value::Int(0))]);
                item_ids.push(item_id);
                remaining -= quantity as u64;
            }
            delivery["station_id"] = serde_json::json!(station);
            delivery["item_ids"] = serde_json::json!(item_ids);
        }
    }
    Ok(delivery.to_string())
}
