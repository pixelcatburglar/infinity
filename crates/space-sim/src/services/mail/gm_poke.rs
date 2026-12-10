//! mailMgr.PokePlayerAboutChatMsgGm from xmppchatclient/xmppchatsvc.py.
//! Presence is read from the live Hub, never from mail storage. The existing
//! production outbox unicasts the highlight notification to the target pilot.
//! Offline or absent targets are refused; no durable mail is created.
use infinity_core::messages::chat as text;
use infinity_service::call::{Call, CallResult, notify_error};
use marshal::Value;
use crate::{client::Client, db::outbox::{Outbox, dispatch_world}, services::chat::gm_moderation};

pub(super) async fn poke(c: &mut Client, call: &Call<'_>) -> CallResult {
    let actor = gm_moderation::require_gm(c)?;
    let (Some(target), Some(channel)) = (call.args.first().and_then(Value::as_int), call.args.get(1).and_then(Value::as_text)) else {
        return Err(notify_error(text::INVALID));
    };
    if target <= 0 { return Err(notify_error(text::INVALID)); }
    if !c.chat.contains_character(&channel, target) { return Err(notify_error(text::POKE_ABSENT)); }
    let mut outbox = Outbox::default();
    outbox.notify_pilot(target, "OnCharacterPokedByGM", vec![Value::Int(actor), Value::str(channel.as_ref())]);
    dispatch_world(Value::None, outbox, &c.world)
}
