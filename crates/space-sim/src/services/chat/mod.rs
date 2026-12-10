//! Chat domain admission and durable room authority for `xmppchatclient/xmppchatsvc.py`
//! and `xmppchannelsettings.py`, using session facts, the SDE map and
//! `game.chat_channels`, `game.chat_channel_members`, `game.chat_gm_mutes` and `game.chat_system_motds`.
//! Occupants and messages remain runtime transport state. Attaching a deadline
//! normalizes the matching plain restriction into a timed record; thereafter plain
//! restrictions and unexpired records apply independently. Scheduler settlement
//! and removal clear only the record, preserving later plain restrictions.
//! Organization ACL subjects resolve current membership, with personal bans and
//! mutes taking precedence. GM-only mute/unmute overlays all admitted rooms with
//! independent durable deadlines. Passwords use MUC forms and shared salted hashes.
//! Proxy-room ownership and client-preference nullsec blackout are unsupported.
pub(crate) mod authority;
pub(crate) mod expiry;
mod xmpp_chat_mgr;
pub(crate) mod gm_moderation;

use infinity_service::call::{Call, CallResult};
use crate::client::Client;

pub(crate) const PERMISSIONS_REFRESH: &str = "__chat_permissions";

pub(super) async fn root(c: &mut Client, call: &Call<'_>) -> Option<CallResult> {
    if call.service == "XmppChatMgr" { xmpp_chat_mgr::dispatch(c, call).await } else { None }
}

#[cfg(all(test, feature = "tests-social"))] mod tests;
