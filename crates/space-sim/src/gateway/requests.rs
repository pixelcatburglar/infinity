//! Decode and route requests from `requestBroker.py:new_eve_public_request`.
//! Uses embedded descriptors, gateway handlers and scoped Lua daily-goal calls;
//! known unsupported actions are refused, unclaimed CDN requests have no payload
//! and other unclaimed requests receive defaults.
use prost_reflect::{DynamicMessage, ReflectMessage, Value};
use tracing::{debug, info, warn};
use {super::{Gateway, Caller, context::HandlerContext, handlers, message::{message, pack, response_for, response_name, set, type_name}, fallback::{known_ids, fill_defaults, unsupported_action, UnsupportedAction}}, infinity_wire::protocol::{Request, Response, now_timestamp}};
use super::error::{FailureCode, GatewayError};

/// Server limit for gateway request log excerpts, in bytes.
const LOG_EXCERPT_LEN: usize = 300;
/// Server limit for nesting when populating default gateway responses.
const DEFAULT_RESPONSE_DEPTH: u32 = 4;
pub(super) async fn handle_request(gw: &Gateway, req: Request, lease: Option<&super::notices::registry::Lease>) -> Response {
    handle_request_at(gw, req, lease, None).await
}
/// Explicit input time for project consumers; ordinary dispatch captures real time.
pub(super) async fn handle_request_at(gw: &Gateway, req: Request, lease: Option<&super::notices::registry::Lease>, at: Option<i64>) -> Response {
    let ctx = req.authoritative_context.clone().unwrap_or_default();
    let user_id = ctx.authenticated_user.map(|u| u.sequential as i64);
    let character_id = ctx.identity.and_then(|i| i.character).or(ctx.active_character).map(|c| c.sequential as i64);
    let caller = Caller { user_id, character_id };
    let admitted_session = character_id.and_then(|id| gw.world.online_session(id));
    let mut rsp = Response {
        dispatched: Some(at.map(|at| { let (seconds, nanos) = infinity_core::time::unix_parts_from_filetime(at); prost_types::Timestamp { seconds, nanos } }).unwrap_or_else(now_timestamp)),
        correlation_uuid: req.correlation_uuid.clone(),
        status_code: http::StatusCode::OK.as_u16() as u32,
        status_message: String::new(),
        payload: None,
        internal_origin: "infinity".into(),
        application_instance_uuid: req.application_instance_uuid.clone(),
    };
    let Some(any) = req.payload else {
        rsp.status_code = FailureCode::BadRequest.status();
        rsp.status_message = FailureCode::BadRequest.status_text().into();
        return rsp;
    };
    let name = type_name(&any.type_url).to_string();
    if super::daily_goals::owns(&name)
        && (!super::daily_goals::supported(&name)
            || (name == super::daily_goals::ADMIN_PROGRESS && req.correlation_uuid.len() != infinity_core::consts::UUID_LEN))
    {
        apply_error(&mut rsp, &name, super::daily_goals::unavailable(&name, &req.correlation_uuid));
        return rsp;
    }
    let Some(desc) = message(&name) else {
        if super::daily_goals::owns(&name) {
            apply_error(&mut rsp, &name, GatewayError::Internal(anyhow::anyhow!("daily goal request descriptor unavailable")));
            return rsp;
        }
        warn!(target: "infinity_server::gateway::requests", "gateway: unknown request type {name}");
        rsp.status_code = FailureCode::BadRequest.status();
        rsp.status_message = FailureCode::BadRequest.status_text().into();
        return rsp;
    };
    let payload = match DynamicMessage::decode(desc, any.value.as_slice()) {
        Ok(m) => m,
        Err(e) => {
            warn!(target: "infinity_server::gateway::requests", "gateway: invalid request payload {name}: {e}");
            apply_error(&mut rsp, &name, GatewayError::refusal(FailureCode::BadRequest));
            return rsp;
        }
    };
    let mut context = match HandlerContext::for_request(gw, caller.clone()).await {
        Ok(context) => context,
        Err(error) => {
            apply_error(&mut rsp, &name, error);
            return rsp;
        }
    };
    context.application_instance_uuid = <[u8; infinity_core::consts::UUID_LEN]>::try_from(req.application_instance_uuid.as_slice()).ok();
    if let (Some(lease), Some(user), Some(character), Some(session)) = (lease, caller.user_id, caller.character_id, admitted_session) {
        if session.user_id == Some(user) && gw.world.online_session(character).is_some_and(|current| current.user_id == Some(user) && current.session_id == session.session_id) {
            lease.bind(&session, |id| gw.world.online_session(id));
        }
    }
    let dispatch = if super::daily_goals::owns(&name) {
        handlers::Dispatch::Claimed(super::daily_goals::handle(&context, &gw.world, &name, &payload, &req.correlation_uuid).await)
    } else if super::corporation_projects::owns(&name) {
        handlers::Dispatch::Claimed(match at {
            Some(at) => super::corporation_projects::handle_at(&context, &gw.world, &name, &payload, &req.correlation_uuid, at).await,
            None => super::corporation_projects::handle(&context, &gw.world, &name, &payload, &req.correlation_uuid).await,
        })
    } else if super::freelance_projects::owns(&name) {
        handlers::Dispatch::Claimed(match at {
            Some(at) => super::freelance_projects::handle_at(&context, &gw.world, &name, &payload, &req.correlation_uuid, at).await,
            None => super::freelance_projects::handle(&context, &gw.world, &name, &payload, &req.correlation_uuid).await,
        })
    } else if super::sov_resources::supported(&name) {
        handlers::Dispatch::Claimed(super::sov_resources::handle(&context, &gw.world, &name, &payload).await)
    } else if super::skyhooks::supported(&name) {
        handlers::Dispatch::Claimed(super::skyhooks::handle(&context, &gw.world, &name, &payload).await)
    } else if super::mercenary_dens::supported(&name) {
        handlers::Dispatch::Claimed(super::mercenary_dens::handle(&context, &gw.world, &name, &payload).await)
    } else if super::workforce::supported(&name) {
        handlers::Dispatch::Claimed(super::workforce::handle(&context, &gw.world, &name, &payload).await)
    } else if super::sov_upgrades::supported(&name) {
        handlers::Dispatch::Claimed(super::sov_upgrades::handle(&context, &gw.world, &name, &payload).await)
    } else if super::sov_fuel::supported(&name) {
        handlers::Dispatch::Claimed(super::sov_fuel::handle(&context, &gw.world, &name, &payload).await)
    } else {
        handlers::handle(&context, &name, &payload).await
    };
    match dispatch {
        handlers::Dispatch::Claimed(Ok(out)) => {
            info!(target: "infinity_server::gateway::requests", "gateway: {name} (char {:?}) -> {}", caller.character_id, out.descriptor().full_name());
            rsp.payload = Some(pack(&out));
        }
        handlers::Dispatch::Unclaimed => apply_unclaimed(&mut rsp, &name, &payload, &caller),
        handlers::Dispatch::Claimed(Err(error)) => apply_error(&mut rsp, &name, error),
    }
    rsp
}

fn apply_unclaimed(rsp: &mut Response, name: &str, payload: &DynamicMessage, caller: &Caller) {
    if let Some(action) = unsupported_action(name) {
        apply_error(rsp, name, GatewayError::refusal(FailureCode::NotImplemented));
        if let UnsupportedAction::TypedFailure = action {
            match response_for(name).and_then(|mut m| { set(&mut m, "unspecified_error", Value::Bool(true))?; Ok(m) }) {
                Ok(m) => rsp.payload = Some(pack(&m)),
                Err(error) => apply_error(rsp, name, GatewayError::Internal(error)),
            }
        }
        return;
    }
    if payload.descriptor().get_field_by_name("no_local_version_available").is_some() {
        // CDN content checkpoints (content/client/flatbuffer/provider.py): no payload
        // means "nothing published", which the client treats as no content.
        debug!(target: "infinity_server::gateway::requests", "gateway: no content for {name}");
        return;
    }
    // Unimplemented: answer with the matching `...Response` so the UI can proceed.
    let rsp_name = response_name(name);
    match rsp_name.as_deref().and_then(message) {
        Some(d) => {
            info!(target: "infinity_server::gateway::requests", "gateway: default reply {} (char {:?}) for {name} {}", d.full_name(), caller.character_id, short_msg(payload));
            let mut m = DynamicMessage::new(d);
            fill_defaults(&mut m, DEFAULT_RESPONSE_DEPTH, &known_ids(payload, caller));
            rsp.payload = Some(pack(&m));
        }
        None => {
            warn!(target: "infinity_server::gateway::requests", "gateway: UNHANDLED {name} (no matching response type) {}", short_msg(payload));
            rsp.status_code = FailureCode::NotImplemented.status();
            rsp.status_message = FailureCode::NotImplemented.status_text().into();
        }
    }
}

fn apply_error(rsp: &mut Response, name: &str, error: GatewayError) {
    match error {
        GatewayError::Response { code, message, payload } => {
            if response_name(name).as_deref() != Some(payload.descriptor().full_name()) {
                rsp.status_code = FailureCode::Internal.status();
                rsp.status_message = FailureCode::Internal.status_text().into();
                return;
            }
            rsp.status_code = code.status();
            rsp.status_message = message.into();
            rsp.payload = Some(pack(&payload));
        }
        GatewayError::Refused { code, message } => {
            rsp.status_code = code.status();
            rsp.status_message = message.into();
        }
        GatewayError::Database(error) => {
            warn!(target: "infinity_server::gateway::requests", "gateway: {name} database failure: {error:#}");
            rsp.status_code = FailureCode::Internal.status();
            rsp.status_message = FailureCode::Internal.status_text().into();
        }
        GatewayError::Internal(error) => {
            warn!(target: "infinity_server::gateway::requests", "gateway: {name} failed: {error:#}");
            rsp.status_code = FailureCode::Internal.status();
            rsp.status_message = FailureCode::Internal.status_text().into();
        }
    }
    // These original messengers unpack their expected typed response before
    // inspecting status. Scope this to implemented requests, never the fallback.
    if rsp.payload.is_none() && ((name.starts_with("eve_public.achievement.") && !name.starts_with("eve_public.achievement.definition.") && handlers::is_implemented(name))
        || super::mercenary_dens::supported(name) || super::freelance_projects::supported(name)) {
        match response_for(name) {
            Ok(mut response) => {
                if super::freelance_projects::supported(name) && response.descriptor().get_field_by_name("unspecified_error").is_some() {
                    if let Err(error) = set(&mut response, "unspecified_error", Value::Bool(true)) {
                        warn!(target: "infinity_server::gateway::requests", "gateway: {name} refusal oneof: {error:#}");
                    }
                }
                rsp.payload = Some(pack(&response));
            }
            Err(error) => warn!(target: "infinity_server::gateway::requests", "gateway: {name} refusal response: {error:#}"),
        }
    }
}
fn short_msg(m: &DynamicMessage) -> String {
    let s = format!("{m}");
    if s.len() > LOG_EXCERPT_LEN {
        format!("{}...", &s[..s.char_indices().take_while(|(i, _)| *i < LOG_EXCERPT_LEN).last().map(|(i, _)| i).unwrap_or(0)])
    } else {
        s
    }
}

#[cfg(all(test, feature = "tests-gateway"))] mod tests;
