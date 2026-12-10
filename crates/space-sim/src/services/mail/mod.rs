//! World-backed communication capabilities and the live GM chat-poke route used by
//! xmppchatclient/xmppchatsvc.py. Pokes use Hub presence and the production outbox,
//! with no mail records; offline targets are refused. Durable mail business, wire
//! projection and mailing-list authority live in infinity-social.
mod runtime;
mod gm_poke;

pub(super) async fn root(c: &mut crate::client::Client, call: &infinity_service::call::Call<'_>) -> Option<infinity_service::call::CallResult> {
    if call.service == "mailMgr" && call.method == "PokePlayerAboutChatMsgGm" {
        Some(gm_poke::poke(c, call).await)
    } else { None }
}
#[cfg(all(test, feature = "tests-social"))]
#[path = "delivery/tests.rs"]
mod delivery_tests;
#[cfg(all(test, feature = "tests-social"))]
mod tests;
