//! Full kill-report rows for Crimewatch and `eve/client/script/ui/shared/neocom/war/warReport.py`.
//! Reads game.killmails and immutable game.killmail_wars; old alliance snapshots remain unknown.
//! Faction affiliation and historical membership reconstruction are unsupported.

use super::{Client, Value}; use infinity_service::call::{db_err, CallResult};
use infinity_service::killmails::{killmail_value, minimum_wars};
use infinity_storage::dao::killmails as dao;


pub(super) async fn killmails(c: &Client, kills: Option<bool>, key: i64, num: i64, before: Option<i64>) -> CallResult {
    let filter = match kills {
        Some(true) => dao::Filter::Kills,
        Some(false) => dao::Filter::Losses,
        None => dao::Filter::Id,
    };
    let mut rows = dao::list(&c.db, filter, key, before, num.clamp(1, 500)).await.map_err(db_err)?;
    let character = c.session.int("charid").unwrap_or(0);
    let corporation = c.session.int("corpid").unwrap_or(0);
    let needs_manager = rows.iter().any(|row| row.report_kind == dao::REPORT_UNPILOTED_ASSET)
        || kills == Some(false) && key == character;
    let manager = if needs_manager && character > 0 && infinity_service::corporation::is_player_corp(corporation) {
        infinity_service::corporation::load(&c.db, character).await?
            .is_some_and(|authority| infinity_service::corporation::asset_manager(&authority, corporation, character))
    } else { false };
    if kills == Some(false) && key == character && manager {
        let corporate = dao::list(&c.db, dao::Filter::AssetLosses, corporation, before, num.clamp(1, 500)).await.map_err(db_err)?;
        rows.extend(corporate);
        rows.sort_unstable_by_key(|row| std::cmp::Reverse(row.kill_id));
        rows.truncate(num.clamp(1, 500) as usize);
    }
    rows.retain(|row| row.report_kind != dao::REPORT_UNPILOTED_ASSET
        || (kills != Some(true) && (row.victim_id == character && character > 0
            || manager && row.victim_id == corporation)));
    if rows.is_empty() { return Ok(Value::list([])); }
    let ids: Vec<_> = rows.iter().map(|row| row.kill_id).collect();
    let projections = dao::wars::by_kills(&c.db, &ids).await.map_err(db_err)?;
    let wars = minimum_wars(&projections);
    Ok(Value::list(rows.into_iter().map(|row| {
        let war_id = wars.get(&row.kill_id).copied();
        killmail_value(row, war_id)
    })))
}

