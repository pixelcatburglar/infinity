//! Full kill-report projections shared by Crimewatch, character combat logs and war reports.
//! Mirrors `eve/client/script/ui/shared/neocom/war/warReport.py` and combat log consumers.
//! Uses stored `game.killmails` rows and immutable `game.killmail_wars` snapshots;
//! faction affiliation and historical membership reconstruction are unsupported.

use std::collections::HashMap;
use infinity_storage::dao::killmails::{self as dao, Killmail};
use marshal::Value;
use crate::values::keyval;

pub fn minimum_wars(projections: &[dao::wars::Projection]) -> HashMap<i64, i64> {
    let mut result = HashMap::new();
    for p in projections {
        result.entry(p.kill_id).and_modify(|id: &mut i64| *id = (*id).min(p.war_id)).or_insert(p.war_id);
    }
    result
}

pub fn killmail_value(r: Killmail, war_id: Option<i64>) -> Value {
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
