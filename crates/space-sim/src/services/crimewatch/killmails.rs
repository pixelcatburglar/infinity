//! Full kill-report rows for Crimewatch and `eve/client/script/ui/shared/neocom/war/warReport.py`.
//! Reads game.killmails and immutable game.killmail_wars; old alliance snapshots remain unknown.
//! Faction affiliation and historical membership reconstruction are unsupported.

use super::{Client, Value}; use infinity_service::call::{db_err, CallResult}; use infinity_service::values::keyval;
use infinity_storage::dao::killmails::{self as dao, Killmail};
use std::collections::HashMap;

pub(crate) fn minimum_wars(projections: &[dao::wars::Projection]) -> HashMap<i64, i64> {
    let mut result = HashMap::new();
    for p in projections {
        result.entry(p.kill_id).and_modify(|id: &mut i64| *id = (*id).min(p.war_id)).or_insert(p.war_id);
    }
    result
}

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

pub(crate) fn killmail_value(r: Killmail, war_id: Option<i64>) -> Value {
    let opt = |v: Option<i64>| v.map(Value::Int).unwrap_or(Value::None);
    keyval([
        ("killID", Value::Int(r.kill_id)),
        ("killTime", Value::Int(r.kill_time)),
        ("solarSystemID", Value::Int(r.solar_system_id)),
        ("moonID", Value::None),
        ("victimCharacterID", opt(r.victim_character_id)),
        ("victimCorporationID", Value::Int(r.victim_corp_id)),
        ("victimAllianceID", opt(r.victim_alliance_id)),
        ("victimFactionID", Value::None),
        ("victimShipTypeID", Value::Int(r.victim_ship_type as i64)),
        ("victimDamageTaken", Value::Int(r.damage_taken.round() as i64)),
        ("finalCharacterID", opt(r.final_char_id)),
        ("finalCorporationID", opt(r.final_corp_id)),
        ("finalAllianceID", opt(r.final_alliance_id)),
        ("finalFactionID", Value::None),
        ("finalShipTypeID", Value::Int(r.final_ship_type as i64)),
        ("finalWeaponTypeID", Value::Int(r.final_weapon_type as i64)),
        ("finalDamageDone", Value::Int(r.final_damage.round() as i64)),
        ("finalSecurityStatus", Value::Float(r.final_sec_status)),
        ("iskLost", Value::Float(r.isk_lost)),
        ("warID", opt(war_id)),
        ("killBlob", Value::unicode(r.blob)),
    ])
}
