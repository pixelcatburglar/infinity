//! Sandboxed Lua RPC, intercept, command, post-commit event and periodic extensions.
//! Scripts use client, world and DAO facades and a typed persistent store.
//! The retained catalogue is loaded for startup validation even when Lua is
//! disabled; VM calls, authored policy pinning and script events are disabled then.
//! Sovereignty authored content uses a separate capability-closed environment in
//! the same VM. Events and process-local ticks carry no synchronous reply.
pub mod host;
pub mod events;
pub mod value;
pub(crate) mod catalogue;
pub mod content;
pub(crate) mod gateway;
mod json;
mod registry;
pub mod reload;
mod runner;
mod vm;

use std::{future::Future, sync::{OnceLock, atomic::{AtomicBool, Ordering}}, time::{Duration, Instant}};
use infinity_core::consts::GM_ROLES;
use crate::{client::Client, db::Db, space::World}; use infinity_service::call::{Call, CallError, CallResult};
use infinity_sde::Sde;
use infinity_config::Config;
use std::sync::Arc;
use registry::{Handler, Registry};
use value::WireValue;

static HOST: OnceLock<Arc<reload::Host>> = OnceLock::new();
static ENABLED: AtomicBool = AtomicBool::new(false);
static EVENTS: OnceLock<tokio::sync::mpsc::UnboundedSender<events::GameEvent>> = OnceLock::new();
static CATALOGUE: OnceLock<Arc<catalogue::Catalogue>> = OnceLock::new();
pub fn enabled() -> bool { ENABLED.load(Ordering::Acquire) }

/// Typed host-missing marker: `development-index` loaders downcast this to
/// classify provider unavailability instead of guessing at message text.
fn host_unavailable() -> CallError {
    CallError::Internal(reload::HostUnavailable.into())
}

pub fn content_policy(namespace: &str) -> Result<content::PinnedPolicy, CallError> {
    let host = HOST.get().ok_or_else(host_unavailable)?;
    content::PinnedPolicy::pin(host.snapshot(), namespace)
}

pub(crate) fn admit_content(policy: &content::PinnedPolicy) -> Result<content::OwnedAdmission, CallError> {
    Ok(HOST.get().ok_or_else(host_unavailable)?.admit(policy)?)
}

/// Loads the complete retained content catalogue once at startup; both the
/// enabled host and the disabled path read the same shared entries.
pub async fn initialize_content(config: &infinity_config::lua::LuaConfig, db: &Db, sde: &Sde) -> anyhow::Result<()> {
    CATALOGUE.set(catalogue::Catalogue::load(db, config, sde).await?)
        .map_err(|_| anyhow::anyhow!("Lua content catalogue already initialized"))
}

/// Retained adaptation definitions without any VM or database read.
pub(crate) fn retained_adaption(namespace: &str, version: &str) -> Result<Arc<content::adaption::Definitions>, CallError> {
    CATALOGUE.get().ok_or_else(host_unavailable)?.adaption(namespace, version)
}

/// Current authenticated resource facts without a VM, admission or database read.
/// Disabled mode uses the last real activation head, never a row or disk-derived
/// substitute for a newly activated current package.
pub(crate) fn current_sov_resources() -> Result<Arc<content::sov_infrastructure::Definitions>, CallError> {
    CATALOGUE.get().ok_or_else(host_unavailable)?.sov_resources(None)
}

/// Exact authenticated historical resource facts, without executing policy.
pub(crate) fn retained_sov_resources(version: &str) -> Result<Arc<content::sov_infrastructure::Definitions>, CallError> {
    CATALOGUE.get().ok_or_else(host_unavailable)?.sov_resources(Some(version))
}

/// Exact authenticated historical skyhook policy, without executing Lua.
pub(crate) fn retained_skyhooks(version: &str) -> Result<Arc<content::skyhooks::Policy>, CallError> {
    CATALOGUE.get().ok_or_else(host_unavailable)?.skyhooks(Some(version))
}
pub(crate) fn retained_sov_upgrades(version: &str) -> Result<Arc<content::sov_upgrades::Definitions>, CallError> {
    CATALOGUE.get().ok_or_else(host_unavailable)?.sov_upgrades(Some(version))
}
pub(crate) fn current_sov_upgrades() -> Result<Arc<content::sov_upgrades::Definitions>, CallError> {
    CATALOGUE.get().ok_or_else(host_unavailable)?.sov_upgrades(None)
}

/// Current authenticated den mechanics, without VM execution or SQL.
pub(crate) fn current_mercenary_dens() -> Result<Arc<content::mercenary_dens::Policy>, CallError> {
    CATALOGUE.get().ok_or_else(host_unavailable)?.mercenary_dens(None)
}
/// Exact historical den mechanics; never reinterpreted against today's SDE.
pub(crate) fn retained_mercenary_dens(version: &str) -> Result<Arc<content::mercenary_dens::Policy>, CallError> {
    CATALOGUE.get().ok_or_else(host_unavailable)?.mercenary_dens(Some(version))
}

/// Current authenticated activity content; no VM execution or SQL.
pub(crate) fn current_mercenary_activities() -> Result<Arc<content::mercenary_activities::Policy>, CallError> {
    CATALOGUE.get().ok_or_else(host_unavailable)?.mercenary_activities(None)
}
/// Exact retained rooms, waves and rewards, including when Lua is disabled.
pub(crate) fn retained_mercenary_activities(version: &str) -> Result<Arc<content::mercenary_activities::Policy>, CallError> {
    CATALOGUE.get().ok_or_else(host_unavailable)?.mercenary_activities(Some(version))
}

pub(crate) fn retained_abyssal(version: &str, digest: &str) -> Result<Arc<content::abyssal::model::CompiledAbyssContent>, CallError> {
    CATALOGUE.get().ok_or_else(host_unavailable)?.abyssal(version, digest)
}

/// Validate a retained identity already checked at startup/publication; no
/// executable policy or admission is supplied.
pub(crate) fn validate_retained_identity(namespace: &str, version: &str) -> Result<(), CallError> {
    CATALOGUE.get().ok_or_else(host_unavailable)?.validate_identity(namespace, version)
}

pub(crate) fn retained_content(namespace: &str, version: &str) -> Result<content::PinnedPolicy, CallError> {
    HOST.get().ok_or_else(host_unavailable)?.catalogue().resolve(namespace, version)
}

/// Narrow access to retained content policies for prepared progress consumers.
#[derive(Clone)]
pub struct RetainedPolicies {
    pub(crate) catalogue: Arc<catalogue::Catalogue>,
    pub(crate) reload: Arc<tokio::sync::Mutex<()>>,
}

impl RetainedPolicies {
    pub(crate) fn resolve(&self, namespace: &str, version: &str) -> Result<content::PinnedPolicy, CallError> {
        self.catalogue.resolve(namespace, version)
    }
    /// Immutable activation history snapshot for one namespace.
    pub(crate) fn activations(&self, namespace: &str) -> Arc<Vec<infinity_storage::dao::lua_content::activations::ActivationRow>> {
        self.catalogue.activations(namespace)
    }
    /// Publication-stability check for a prepared delivery: false when a reload
    /// is in flight (never waits) or the namespace head moved since prepare.
    pub(crate) fn is_current(&self, namespace: &str, ordinal: Option<i64>) -> bool {
        let Ok(_guard) = self.reload.try_lock() else { return false };
        self.catalogue.head(namespace) == ordinal
    }
}

pub fn retained_policies() -> Result<RetainedPolicies, CallError> {
    if !enabled() {
        return Err(host_unavailable());
    }
    Ok(HOST.get().ok_or_else(host_unavailable)?.policies())
}


pub async fn start(config: &Config, db: &Db, sde: &Arc<Sde>, world: &Arc<World>, hub: &Arc<crate::chat::Hub>) -> anyhow::Result<()> {
    if !config.lua.enabled { return Ok(()); }
    let catalogue = CATALOGUE.get().cloned().ok_or_else(|| anyhow::anyhow!("Lua content catalogue is not initialized"))?;
    let pilots = host::pilots::Pilots::new(db, hub.clone()).await.map_err(|error| anyhow::anyhow!("{error:?}"))?;
    let resources = host::Resources { db: db.clone(), sde: sde.clone(), world: world.clone(), pilots, store_value_limit_bytes: config.lua.store_value_limit_bytes };
    let host = Arc::new(reload::Host::new(config.lua.clone(), resources, catalogue).await?);
    HOST.set(host).map_err(|_| anyhow::anyhow!("Lua host already initialized"))?;
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    EVENTS.set(tx).map_err(|_| anyhow::anyhow!("Lua event runner already initialized"))?;
    let host = HOST.get().expect("initialized Lua host");
    tokio::spawn(runner::run(host.config.clone(), host.subscribe(), rx));
    ENABLED.store(true, Ordering::Release);
    Ok(())
}

async fn invoke(c: &mut Client, host: &Arc<reload::Host>, registry: &Registry, handler: &Handler, args: Vec<mlua::Value>, query: Option<(i64, crate::services::sovereignty::queries::Query)>, content: Option<host::client::ContentInvocation<'_>>) -> Result<mlua::MultiValue, CallError> {
    let deadline = Instant::now() + Duration::from_millis(host.config.call_budget_ms);
    let invocation = vm::budgeted_invocation(&registry.lua, handler.function.clone(), &host.config, deadline).map_err(|e| CallError::Internal(e.into()))?;
    let future = host::client::invoke(c, &registry.lua, invocation, args, tokio::time::Instant::from_std(deadline), query, content);
    let mut future = std::pin::pin!(future);
    let guarded = std::future::poll_fn(|cx| {
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| future.as_mut().poll(cx))) {
            Ok(result) => result,
            Err(_) => std::task::Poll::Ready(Err(CallError::Internal(anyhow::anyhow!("Lua runtime panic")))),
        }
    });
    let result = guarded.await;
    if let Err(CallError::Internal(error)) = &result {
        tracing::warn!(target: "infinity_server::lua", script = %handler.script, definition_line = ?handler.function.info().line_defined, "Lua handler failed: {error:#}");
    }
    result
}


pub async fn dispatch(c: &mut Client, call: &Call<'_>) -> Option<CallResult> {
    let Some(host) = HOST.get() else {
        return if host::client::abyssal::claimed(call) || call.service == "devIndexManager" && sovereignty_claimed(call) { Some(Err(host_unavailable())) } else { None };
    };
    dispatch_host(c, call, host).await
}

async fn dispatch_host(c: &mut Client, call: &Call<'_>, host: &Arc<reload::Host>) -> Option<CallResult> {
    let character = c.session.int("charid");
    let system = c.session.int("solarsystemid");
    let registry = host.snapshot();
    if sovereignty_claimed(call) && !registry.claims.rpc.contains_key(&(call.service.to_owned(), call.method.to_owned())) {
        return if call.service == "devIndexManager" { Some(Err(host_unavailable())) } else { None };
    }
    let query = if sovereignty_claimed(call) && !crate::services::skyhooks::rpc::claimed(call) && !host::client::sov_upgrades::claimed(call) {
        match sovereignty_query(call, character, system) {
            Ok(query) => Some(query),
            Err(error) => return Some(Err(error)),
        }
    } else { None };
    if let Some(handler) = registry.claims.intercepts.get(&(call.service.to_owned(), call.method.to_owned())) {
        let args = match (registry.lua.pack(WireValue(marshal::Value::Tuple(call.args.to_vec()))), registry.lua.pack(WireValue(call.kwargs.clone()))) {
            (Ok(args), Ok(kwargs)) => vec![args, kwargs],
            (Err(error), _) | (_, Err(error)) => return Some(Err(CallError::Internal(error.into()))),
        };
        match invoke(c, host, &registry, handler, args, None, None).await.and_then(intercept_result) {
            Ok(()) => {}
            Err(error) => return Some(Err(error)),
        }
    }
    let exact = (call.service.to_owned(), call.method.to_owned());
    let wildcard = (call.service.to_owned(), "*".to_owned());
    let (handler, is_wildcard) = match registry.claims.rpc.get(&exact) {
        Some(handler) => (handler, false),
        None if sovereignty_claimed(call) || host::client::abyssal::claimed(call) || call.service == "shipAdaptionMgr" => return None,
        None => (registry.claims.rpc.get(&wildcard)?, true),
    };
    let content = if host::client::abyssal::claimed(call) {
        let pin = match content::PinnedPolicy::pin(registry.clone(), content::abyssal::NAMESPACE) {
            Ok(pin) => pin, Err(error) => return Some(Err(error)),
        };
        match host::client::abyssal::Invocation::capture(c, call, pin) {
            Ok(invocation) => Some(host::client::ContentInvocation::Abyssal(invocation)),
            Err(error) => return Some(Err(error)),
        }
    } else if crate::services::skyhooks::rpc::claimed(call) {
        Some(host::client::ContentInvocation::Skyhooks(host::client::skyhooks::Invocation::capture(c, call)))
    } else if host::client::sov_upgrades::claimed(call) {
        match host::client::sov_upgrades::Invocation::capture(c, call) {
            Ok(invocation) => Some(host::client::ContentInvocation::SovUpgrades(invocation)),
            Err(error) => return Some(Err(error)),
        }
    } else if call.service == "shipAdaptionMgr" {
        let pin = match content::PinnedPolicy::pin(registry.clone(), "ship_adaption") { Ok(pin) => pin, Err(error) => return Some(Err(error)) };
        let Some(definitions) = pin.adaption() else { return Some(Err(infinity_service::call::db_err(anyhow::anyhow!("missing adaptation definitions")))) };
        let request = match crate::services::ship_adaption::model::decode(call, c.login.user_id, character.unwrap_or(0), definitions.quoted_count()) {
            Some(request) => request,
            None => return Some(Err(crate::services::ship_adaption::operations::refusal(definitions, content::adaption::INVALID))),
        };
        Some(host::client::ContentInvocation::Adaption(host::client::AdaptionInvocation { host, pin, request, identity: infinity_service::identity::Identity::from_session(&c.session), user: c.login.user_id }))
    } else if call.service == "fighterMgr" {
        let pin = if matches!(call.method, "LoadFightersToTube" | "LaunchFightersFromTubes" | "GetFighterAbilityRearmPerChargeBonusTime" | "CmdActivateAbilitySlots") {
            match content::PinnedPolicy::pin(registry.clone(), crate::lua::content::fighters::NAMESPACE) {
                Ok(pin) => Some(pin),
                Err(error) => return Some(Err(error)),
            }
        } else { None };
        Some(host::client::ContentInvocation::Fighter(host::client::fighters::FighterInvocation {
            identity: infinity_service::identity::Identity::from_session(&c.session), user: c.login.user_id, host: host.clone(), pin,
        }))
    } else { None };
    let args = match (registry.lua.pack(WireValue(marshal::Value::Tuple(call.args.to_vec()))), registry.lua.pack(WireValue(call.kwargs.clone()))) {
        (Ok(args), Ok(kwargs)) => vec![args, kwargs],
        (Err(error), _) | (_, Err(error)) => return Some(Err(CallError::Internal(error.into()))),
    };
    match invoke(c, host, &registry, handler, args, query.map(|query| (character.unwrap_or(0), query)), content).await {
        Ok(mut result) => {
            let result = result.pop_front().unwrap_or(mlua::Value::Nil);
            if result.is_nil() && is_wildcard { return None; }
            if crate::services::lua_fixed_claimed(call) {
                let mut seen = infinity_core::poison::lock_or_exit(registry.overrides.lock());
                if seen.insert(exact) { tracing::info!(target: "infinity_server::lua", script = %handler.script, "Lua overrides fixed core answer {}::{}", call.service, call.method); }
            }
            Some(value::from_lua(result).map_err(|e| CallError::Internal(e.into())))
        }
        Err(error) => Some(Err(error)),
    }
}

pub(crate) fn sovereignty_claimed(call: &Call<'_>) -> bool {
    crate::services::skyhooks::rpc::claimed(call) || host::client::sov_upgrades::claimed(call) || matches!((call.service, call.method),
        ("sovMgr", "GetSystemSovereigntyInfo" | "GetInfrastructureHubInfo" | "GetSovStructuresInfoForSolarSystem" | "GetSovStructuresInfoForLocalSolarSystem")
        | ("allianceRegistry", "GetAllianceSovereigntyStructuresInfo" | "GetCapitalSystemInfo" | "SetCapitalSystem" | "CancelCapitalSystemTransition" | "GetPrimeTimeInfo" | "SetPrimeHour")
        | ("devIndexManager", "GetDevelopmentIndicesForSystem" | "GetAllDevelopmentIndices"))
}

fn sovereignty_query(call: &Call<'_>, character: Option<i64>, system: Option<i64>) -> Result<crate::services::sovereignty::queries::Query, CallError> {
    use crate::services::sovereignty::queries::Query;
    use marshal::Value;
    let invalid = || CallError::Internal(anyhow::anyhow!("invalid sovereignty request scope"));
    if !character.is_some_and(|id| id > 0) || !(matches!(call.kwargs, Value::None) || matches!(call.kwargs, Value::Dict(v) if v.is_empty())) {
        return Err(invalid());
    }
    let query = match (call.service, call.method, call.args) {
        ("sovMgr", "GetSystemSovereigntyInfo", [Value::Int(id)]) if *id > 0 => Query::SystemSovereigntyInfo { system_id: *id },
        ("sovMgr", "GetInfrastructureHubInfo", [Value::Int(id)]) if *id > 0 => Query::InfrastructureHubInfo { system_id: *id },
        ("sovMgr", "GetSovStructuresInfoForSolarSystem", [Value::Int(id)]) if *id > 0 => Query::Structures { system_id: *id },
        ("sovMgr", "GetSovStructuresInfoForLocalSolarSystem", []) => Query::Structures { system_id: system.filter(|id| *id > 0).ok_or_else(invalid)? },
        ("allianceRegistry", method @ ("SetCapitalSystem" | "CancelCapitalSystemTransition" | "GetPrimeTimeInfo" | "SetPrimeHour"), args) if call.bound => {
            let Some(Value::Tuple(values)) = call.bind_params else { return Err(invalid()) };
            let [Value::Int(alliance), Value::Int(1)] = values.as_slice() else { return Err(invalid()) };
            if *alliance <= 0 { return Err(invalid()); }
            use crate::services::sovereignty::policy::council::Action;
            let action = match (method, args) {
                ("SetCapitalSystem", [Value::Int(system)]) if *system > 0 => Action::Select(*system),
                ("CancelCapitalSystemTransition", []) => Action::Cancel,
                ("GetPrimeTimeInfo", []) => Action::PrimeInfo,
                ("SetPrimeHour", [Value::Int(hour)]) => Action::Prime(*hour),
                _ => return Err(invalid()),
            };
            Query::AlliancePolicy { alliance_id: *alliance, action }
        }
        ("allianceRegistry", method, []) if call.bound => {
            let Some(Value::Tuple(values)) = call.bind_params else { return Err(invalid()) };
            let [Value::Int(alliance), Value::Int(1)] = values.as_slice() else { return Err(invalid()) };
            if *alliance <= 0 { return Err(invalid()); }
            match method {
                "GetAllianceSovereigntyStructuresInfo" => Query::AllianceStructures { alliance_id: *alliance },
                "GetCapitalSystemInfo" => Query::CapitalSystemInfo { alliance_id: *alliance },
                _ => return Err(invalid()),
            }
        }
        ("devIndexManager", "GetDevelopmentIndicesForSystem", [Value::Int(id)])
            if *id > 0 && !call.bound && call.bind_params.is_none() => Query::DevelopmentIndices { system_id: *id },
        ("devIndexManager", "GetAllDevelopmentIndices", [])
            if !call.bound && call.bind_params.is_none() => Query::AllDevelopmentIndices,
        _ => return Err(invalid()),
    };
    Ok(query)
}

fn intercept_result(mut values: mlua::MultiValue) -> Result<(), CallError> {
    match (values.pop_front(), values.pop_front(), values.is_empty()) {
        (Some(mlua::Value::Boolean(true)), None, true) => Ok(()),
        (Some(mlua::Value::Boolean(false)), Some(mlua::Value::String(message)), true) => {
            let message = message.to_str().map_err(|error| CallError::Internal(error.into()))?;
            Err(CallError::User { msg: message.to_owned(), dict: Vec::new() })
        }
        _ => Err(CallError::Internal(anyhow::anyhow!("invalid Lua intercept result"))),
    }
}

pub async fn command(c: &mut Client, name: &str, args: &[String]) -> Option<Result<String, CallError>> {
    let host = HOST.get()?;
    if name == "lua" {
        if c.login.role & GM_ROLES == 0 { return Some(Err(infinity_service::call::notify_error(infinity_core::messages::gm::GM_ROLE_REQUIRED))); }
        return Some(match args {
            [arg] if arg == "reload" => match host.reload().await { Ok(()) => Ok(infinity_core::messages::gm::LUA_RELOADED.into()), Err(error) => Ok(infinity_core::messages::gm::lua_reload_failed(&format!("{error:#}"))) },
            [arg] if arg == "list" => {
                let registry = host.snapshot();
                let mut entries: Vec<_> = registry.claims.rpc.iter().map(|((svc, method), h)| format!("{}: {}::{}", h.script, svc, method)).collect();
                entries.extend(registry.claims.commands.iter().map(|(name, cmd)| format!("{}: /{}", cmd.handler.script, name)));
                entries.extend(registry.claims.intercepts.iter().map(|((svc, method), h)| format!("{}: intercept {}::{}", h.script, svc, method)));
                entries.extend(registry.claims.events.iter().flat_map(|(event, handlers)| handlers.iter().map(move |h| format!("{}: event {}", h.script, event))));
                entries.extend(registry.claims.ticks.iter().map(|tick| format!("{}: tick {} interval_ms={} skipped={}", tick.handler.script, tick.name, tick.interval.as_millis(), tick.skipped.load(Ordering::Relaxed))));
                entries.extend(registry.claims.scripts.iter().map(|name| format!("script: {name} root={}", registry.claims.script_roots[name].display())));
                entries.sort();
                entries.push(format!("memory={} MiB, time={} ms, instructions={}, interval={}", host.config.memory_limit_mb, host.config.call_budget_ms, host.config.call_budget_instructions, host.config.instruction_hook_interval));
                Ok(infinity_core::messages::gm::lua_list(&entries.join("\n")))
            }
            _ => Ok(infinity_core::messages::gm::LUA_HELP.into()),
        });
    }
    let registry = host.snapshot();
    let command = registry.claims.commands.get(name)?;
    if command.gm && c.login.role & GM_ROLES == 0 { return Some(Err(infinity_service::call::notify_error(infinity_core::messages::gm::GM_ROLE_REQUIRED))); }
    let args = match registry.lua.create_sequence_from(args.iter().map(String::as_str)) { Ok(args) => vec![mlua::Value::Table(args)], Err(error) => return Some(Err(CallError::Internal(error.into()))) };
    Some(match invoke(c, host, &registry, &command.handler, args, None, None).await {
        Ok(mut values) => match values.pop_front() { Some(mlua::Value::String(s)) => s.to_str().map(|s| s.to_owned()).map_err(|e| CallError::Internal(e.into())), _ => Err(CallError::Internal(anyhow::anyhow!("Lua command must return a string"))) },
        Err(error) => Err(error),
    })
}

pub fn command_help() -> Vec<(String, String)> {
    let Some(host) = HOST.get() else { return Vec::new() };
    let registry = host.snapshot();
    let mut result: Vec<_> = registry.claims.commands.iter().map(|(name, cmd)| (name.clone(), cmd.help.clone())).collect();
    result.push(("lua".into(), infinity_core::messages::gm::LUA_HELP.into()));
    result.sort();
    result
}

pub(crate) fn on_event(event: events::GameEvent) {
    if let Some(sender) = EVENTS.get() {
        if sender.send(event).is_err() { tracing::warn!(target: "infinity_server::lua", "Lua event runner stopped"); }
    }
}

struct HookGuard(std::sync::Arc<std::sync::Mutex<Option<mlua::Thread>>>);
impl Drop for HookGuard {
    fn drop(&mut self) {
        if let Some(thread) = infinity_core::poison::lock_or_exit(self.0.lock()).take() { thread.remove_hook(); }
    }
}

async fn invoke_event(registry: &Registry, config: &infinity_config::lua::LuaConfig, event: &events::GameEvent) {
    let Some(handlers) = registry.claims.events.get(event.kind()) else { return };
    for handler in handlers {
        let result = invoke_no_context(registry, config, handler, event.to_lua(&registry.lua).map(mlua::Value::Table)).await;
        if let Err(error) = result { tracing::warn!(target: "infinity_server::lua", script = %handler.script, event = event.kind(), "Lua event handler failed: {error}"); }
    }
}

async fn invoke_no_context(registry: &Registry, config: &infinity_config::lua::LuaConfig, handler: &Handler, argument: mlua::Result<mlua::Value>) -> mlua::Result<()> {
    let future = async {
        let deadline = Instant::now() + Duration::from_millis(config.call_budget_ms);
        let timeout = tokio::time::Instant::now() + Duration::from_millis(config.call_budget_ms);
        let invocation = vm::budgeted_invocation(&registry.lua, handler.function.clone(), config, deadline)?;
        let call = invocation.function.call_async::<()>(argument?);
        tokio::pin!(call);
        let _guard = HookGuard(invocation.hook_thread);
        tokio::select! {
            biased;
            _ = tokio::time::sleep_until(timeout) => Err(vm::budget_exceeded()),
            result = &mut call => result,
        }
    };
    let mut future = std::pin::pin!(future);
    std::future::poll_fn(|cx| match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| future.as_mut().poll(cx))) {
        Ok(result) => result,
        Err(_) => std::task::Poll::Ready(Err(mlua::Error::runtime("Lua runtime panic"))),
    }).await
}

#[cfg(all(test, any(feature = "tests-content", feature = "tests-gateway", feature = "tests-lua")))]
pub(crate) mod tests;
