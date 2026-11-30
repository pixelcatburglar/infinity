//! Point and bookmark navigation and ballpark diagnostics for `michelle.py`.
//! Bookmarks are resolved from the bookmark service; movement uses the system actor.
//! Bubble IDs use the solar system ID, not an original-server bubble algorithm.
//! Fleet bookmark warps forward the request's `fleetFormationSettings` dictionary
//! to fleet authorization; single-pilot requests ignore it.
use super::*;
use infinity_core::time::filetime_now;
use infinity_core::consts::GM_ROLES;
use crate::services::fleets; use infinity_social::bookmarks::navigation; use infinity_service::call::notify_error;


pub(super) async fn goto_point(c: &Client, destination: infinity_core::vector::V3) -> CallResult {
    if !destination.iter().all(|v| v.is_finite()) { return Ok(Value::None) }
    movement(&Identity::from_session(&c.session), &c.world, c.session.int("solarsystemid"), crate::space::system::navigation::NavigationCommand::Point(destination)).await
}

async fn destination(c: &Client, id: i64) -> Result<Option<navigation::Destination>, CallError> {
    let destination = navigation::resolve_for_use(&c.db, &c.sde, c.session.int("charid"), id).await?;
    if c.session.int("solarsystemid") != Some(destination.system) { return Ok(None) };
    Ok(Some(destination))
}

pub(super) async fn goto_bookmark(c: &Client, id: i64) -> CallResult {
    let Some(destination) = destination(c, id).await? else { return Ok(Value::None) };
    goto_point(c, destination.pos).await
}

pub(super) async fn align_bookmark(c: &Client, id: i64) -> CallResult {
    let Some(destination) = destination(c, id).await? else { return Ok(Value::None) };
    movement(&Identity::from_session(&c.session), &c.world, c.session.int("solarsystemid"),
        crate::space::system::navigation::NavigationCommand::AlignToPoint { point: destination.pos }).await
}

pub(super) async fn warp_bookmark(c: &Client, id: i64, min_range: f64, fleet: bool, formation_wire: Option<&Value>) -> CallResult {
    if !min_range.is_finite() { return Ok(Value::None); }
    let Some(destination) = destination(c, id).await? else { return Ok(Value::None) };
    let order = if fleet { Some(fleets::warp::authorize(c, formation_wire).await?) } else { None };
    warp_destination(&Identity::from_session(&c.session), &c.db, &c.world, c.session.int("solarsystemid"), order, WarpDestination::Ordinary { point: destination.pos, object_radius: None, min_range }, None, Value::dict([("bookmarkID", Value::Int(destination.bookmark_id))])).await
}

pub(super) async fn relativity(c: &Client, reference: infinity_core::vector::V3) -> CallResult {
    if !reference.iter().all(|v| v.is_finite()) { return Ok(Value::None); }
    let (Some(system), Some(ship)) = (c.session.int("solarsystemid"), Identity::from_session(&c.session).ship_id) else { return Ok(Value::None) };
    let Some((pos, tick)) = c.world.with(system, move |s| Some((s.sample_position(ship)?, s.current_time()))).await.flatten() else { return Ok(Value::None) };
    let diff = (pos[0] - reference[0]).hypot(pos[1] - reference[1]).hypot(pos[2] - reference[2]);
    let now = filetime_now();
    Ok(Value::tuple([Value::Float(diff), Value::Float(pos[0]), Value::Float(pos[1]), Value::Float(pos[2]), Value::Int(tick), Value::Int(now), Value::Int(now)]))
}

pub(super) async fn bubble_id(c: &Client) -> CallResult {
    let denied = || notify_error(messages::gm::GM_ROLE_REQUIRED);
    if c.login.role & GM_ROLES == 0 { return Err(denied()); }
    let (Some(system), Some(ship)) = (c.session.int("solarsystemid"), Identity::from_session(&c.session).ship_id) else { return Err(denied()) };
    if !c.world.with(system, move |s| s.ball(ship).is_some()).await.unwrap_or(false) { return Err(denied()); }
    Ok(Value::Int(system))
}
