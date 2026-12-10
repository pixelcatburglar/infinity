//! Public secure-container deadline reads for `infosvc.py:UpdateDataSecureContainer`.
//! The current System's Ball and Deployable are authoritative; no tables are read
//! and the deadline is not renewed. Free, missing and terminal roots are refused;
//! anchoring and unanchoring remain readable. Password and inventory access are
//! separate operations and are not granted by this query.
use super::*;

pub(super) async fn get(c: &Client, call: &Call<'_>) -> CallResult {
    let [item] = super::lifecycle_args::<1>(c, call)?;
    let invalid = || infinity_service::call::notify_error(infinity_core::messages::STRUCTURE_OPERATION_INVALID);
    let expected = infinity_core::session::OnlineSession::from_session(&c.session).ok_or_else(invalid)?;
    let system = expected.system_id.ok_or_else(invalid)?;
    let ship = expected.ship_id.ok_or_else(invalid)?;
    if expected.user_id != Some(c.login.user_id) || Some(system) != c.session.int("solarsystemid") { return Err(invalid()); }
    let sde = c.sde.clone();
    c.world.with(system, move |s| {
        if !s.combat_session_current(expected.character_id, Some(&expected)) { return Err(invalid()); }
        s.authorize_own_hull(expected.character_id, ship).map_err(|_| invalid())?;
        let ball = s.ball(item).ok_or_else(invalid)?;
        let row = s.deployable(item).ok_or_else(invalid)?;
        // On this exact deployment/revision the shared terminal query is true
        // precisely when no terminal owns the root; phase claims stay readable.
        if ball.free || !crate::services::inventory::secure::secure_type(&sde, ball.type_id)
            || !s.terminal_released(item, row.deployment_id, row.current.revision, row.current.revision) {
            return Err(invalid());
        }
        Ok(Value::Int(row.current.expires_at))
    }).await.ok_or_else(invalid)?
}

#[cfg(all(test, feature = "tests-ships"))]
mod tests;
