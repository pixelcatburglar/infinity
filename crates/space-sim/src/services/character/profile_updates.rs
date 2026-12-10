//! Post-commit live character identity updates for rename and recustomization.
//! Mirrors session genderID/bloodlineID and xmppchatsvc owner presence.
//! Takes committed social results and existing online presence, without database
//! reads or notifications inside a social transaction. Offline profiles reload at selection.
use crate::client::Client;
use infinity_social::character::rename::ProfileUpdate;
use marshal::Value;

/// Call only after a successful mutation; never refresh identity on an RPC refusal.
pub(crate) fn apply(c: &mut Client, update: &ProfileUpdate) {
    if c.session.int("charid") == Some(update.character_id) {
        c.change_session(vec![
            ("genderID", Value::Int(update.gender_id)),
            ("bloodlineID", Value::Int(update.bloodline_id)),
        ]);
    }
    if let Some(online) = c.world.online_session(update.character_id) {
        c.chat.set_profile(update.character_id, &update.name, update.gender_id,
            online.corporation_id.unwrap_or(0), online.alliance_id, online.faction_id, online.role);
    }
}
