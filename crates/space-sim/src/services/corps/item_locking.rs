//! itemLocking transport adapter; current-membership reads are owned by infinity-social.
use super::*;
pub(super) async fn dispatch(c: &mut Client, call: &Call<'_>) -> Option<CallResult> {
    if call.service != "itemLocking" { return None; }
    match call.method {
        "GetItemsByLocation" | "GetLockedItemLocations" => Some(infinity_social::corps::item_locking::handle(&c.db, &c.sde, c.session.int("charid").unwrap_or(0), call).await),
        _ => None,
    }
}
