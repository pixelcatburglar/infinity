//! Atomic settlement of frozen daily rewards through canonical economy owners.
//! Uses daily goals, rewards, balances, free SP, hangars and account PLEX receipts.
//! The upper caller retains policy admission, the economic lock, runner and dispatch.
use infinity_core::consts::{CORP_HERALDRY, FLAG_HANGAR};
use std::future::Future;
use infinity_service::{outbox::Notifications, facts::{FactContext, FactOrigin, LoyaltyReason}, subscriptions as rules};
use infinity_storage::{Executor, dao::{accounts::subscriptions, characters::{attributes, clones, social}, daily_goals::{instances, rewards}, items::transfers}};
use infinity_economy::{wallets, plex_vault::{self, PlexNotices, VaultAudience, VaultChange, VaultContext, VaultKind}};
use infinity_sde::Sde;
use marshal::Value;
use crate::standings::{self, LoyaltyEvents, LoyaltyMutation};
use super::{Error, GoalView};

pub enum Outcome { Done, Stale }
pub trait Effects: Notifications + PlexNotices + LoyaltyEvents + wallets::WalletEvents {
    type Notice;
    fn redeemed(&mut self, notice: Self::Notice);
    fn item_changed(&mut self, tx: &(impl Executor + ?Sized), sde: &Sde, item_id: i64, character: i64) -> impl Future<Output = Result<(), Error>> + Send;
    fn evermarks(&mut self, goal: &instances::GoalRow, asset: &rewards::RewardRow, at: i64) -> Result<(), Error>;
}

/// Recheck every captured settlement input under the original lock order.
/// A stale result is retried by the caller without consuming the managed SQL retry budget.
pub async fn settle<O: Effects>(tx: &(impl Executor + ?Sized), outbox: &mut O, sde: &Sde, prepared: &GoalView, user: i64, character: i64, id: &str, grade_revision: i64, location: Option<(Option<i64>, Option<i64>)>, current_location: bool, at: i64, notice: Result<O::Notice, Error>) -> Result<Outcome, Error> {
    let goal = instances::lock_sorted(tx, character, &[id.to_owned()]).await?.pop().ok_or(Error::Missing)?;
    let notice = notice?;
    let locked_grade = subscriptions::lock(tx, user).await?;
    let locked_location = if location.is_some() {
        let state = clones::lock_character(tx, character).await?.ok_or(Error::Forbidden)?;
        Some((state.station_id, social::home_station_id(tx, character).await?))
    } else { None };
    let mut assets = rewards::list(tx, character, id, true).await?;
    if goal != prepared.goal || assets != prepared.rewards || locked_grade.revision != grade_revision || locked_location != location { return Ok(Outcome::Stale); }
    if !assets.is_empty() && assets.iter().all(|r| r.claimed_at.is_some()) { outbox.redeemed(notice); return Ok(Outcome::Done); }
    if goal.completed_at.is_none() || goal.progress != goal.target || goal.voided_at.is_some() { return Err(Error::Forbidden); }
    let omega = rules::effective_grade(&locked_grade, at) == rules::OMEGA;
    let eligible = |reward: &rewards::RewardRow| reward.claimed_at.is_none() && (!reward.omega_required || goal.earned_omega || omega);
    if !assets.iter().any(eligible) {
        if assets.iter().any(|r| r.claimed_at.is_some()) { outbox.redeemed(notice); return Ok(Outcome::Done); }
        return Err(Error::Forbidden);
    }
    let destination = if assets.iter().any(|r| r.unit == "item" && eligible(r)) {
        let (current, home) = locked_location.ok_or(Error::Forbidden)?;
        let station = if current_location { current } else { home };
        Some(station.filter(|station| sde.map.station(*station).is_some()).ok_or(Error::Forbidden)?)
    } else { None };
    for asset in &mut assets {
        if !eligible(asset) { continue; }
        if !asset.earned {
            if !rewards::earn(tx, character, id, asset.reward_index, asset.revision).await? { return Err(Error::Unavailable); }
            asset.earned = true;
            asset.revision += 1;
        }
        let mut item = None;
        let mut plex_reference = None;
        match asset.unit.as_str() {
            "isk" => wallets::credit(tx, outbox, character, asset.amount_isk.ok_or(Error::Invalid)?).await?,
            "lp" => {
                let amount = i64::try_from(asset.amount_units.ok_or(Error::Invalid)?).map_err(|_| Error::Invalid)?;
                standings::add_lp(tx, outbox, character, asset.issuer_id.ok_or(Error::Invalid)?, amount, LoyaltyMutation { reason: LoyaltyReason::DailyReward, occurred_at: at, context: FactContext { corporation_id: None, alliance_id: None, faction_id: None, ship_id: None, ship_type_id: None, system_id: None, station_id: None, origin: FactOrigin::Natural } }).await?;
            }
            "sp" => {
                let amount = i64::try_from(asset.amount_units.ok_or(Error::Invalid)?).map_err(|_| Error::Invalid)?;
                let balance = attributes::grant_free_points(tx, character, amount).await?.ok_or(Error::Unavailable)?;
                outbox.notify_pilot(character, "OnFreeSkillPointsChanged", vec![Value::Int(balance)]);
            }
            "item" => {
                let station = destination.ok_or(Error::Forbidden)?;
                let amount = i32::try_from(asset.amount_units.ok_or(Error::Invalid)?).map_err(|_| Error::Invalid)?;
                let item_id = transfers::insert(tx, asset.type_id.ok_or(Error::Invalid)?, character, station, FLAG_HANGAR, i64::from(amount)).await?;
                outbox.item_changed(tx, sde, item_id, character).await?;
                item = Some(item_id);
            }
            "plex" => {
                let amount = i128::from(asset.amount_units.ok_or(Error::Invalid)?);
                let reference = infinity_storage::dao::accounts::plex::reference(tx).await?;
                plex_vault::change_in(tx, outbox, user, Some(character), VaultChange::Add(amount), VaultContext { kind: VaultKind::DailyReward, item_id: None, reference: Some(reference) }, VaultAudience::Account).await?.ok_or(Error::Unavailable)?;
                plex_reference = Some(reference);
            }
            _ => return Err(Error::Invalid),
        }
        let reward_location = if asset.unit == "item" { destination } else { None };
        if !rewards::claim(tx, character, id, asset.reward_index, asset.revision, at, reward_location, item, plex_reference).await? { return Err(Error::Unavailable); }
        asset.claimed_at = Some(at);
        asset.location_id = reward_location;
        asset.item_id = item;
        asset.plex_reference = plex_reference;
        asset.revision += 1;
        if asset.unit == "lp" && asset.issuer_id == Some(CORP_HERALDRY) { outbox.evermarks(&goal, asset, at)?; }
    }
    let has_unclaimed = assets.iter().any(|r| r.claimed_at.is_none());
    if !instances::set_unclaimed(tx, character, id, goal.revision, has_unclaimed).await? { return Err(Error::Unavailable); }
    outbox.redeemed(notice);
    Ok(Outcome::Done)
}

/// Capture grade revision and item destinations before the economic lock.
pub async fn capture<P: super::policy::Policy>(ex: &(impl Executor + ?Sized), prepared: &super::queries::ReadGoal<P>, user: i64, character: i64, id: &str) -> Result<(i64, Option<(Option<i64>, Option<i64>)>), Error> {
    let keys = prepared.policy.project(&super::policy::ProjectInput { entries: vec![super::policy::Projection { key: id.to_owned(), selected: true }] })?;
    if !keys.keys.iter().any(|key| key == id) { return Err(Error::Missing); }
    let grade_revision = subscriptions::by_user(ex, user).await?.revision;
    let location = if prepared.view.rewards.iter().any(|r| r.unit == "item" && r.claimed_at.is_none()) {
        let current = infinity_storage::dao::characters::ship::current(ex, character).await?.ok_or(Error::Forbidden)?.station;
        let home = social::home_station_id(ex, character).await?;
        Some((current, home))
    } else { None };
    Ok((grade_revision, location))
}
