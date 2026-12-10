//! Exact planet/star definition and owned Hub resource gateway reads.
//! Mirrors `sovereignty/resource/client/messenger.py` and the real Hub controller.
//! Static facts come only from compiled retained content; Hub ownership comes from
//! current sovereignty snapshots. Planet harvest comes only from live active
//! skyhooks; workforce uses the committed network and upgrade allocation projection.
use std::sync::Arc;
use prost_reflect::{DynamicMessage, ReflectMessage, Value};
use infinity_storage::dao::{sovereignty::structures, characters::roles};
use crate::lua::{self, content::sov_infrastructure::{Definitions, NAMESPACE}, gateway::{GatewayInvocationIdentity, GatewayOperation}};
use super::{context::HandlerContext, error::{FailureCode, GatewayError}, message::{self, child, nested, sequential, set}};

pub(crate) const PLANETS: &str = "eve_public.sovereignty.resource.planet.api.GetAllDefinitionsRequest";
pub(crate) const VERSION: &str = "eve_public.sovereignty.resource.planet.api.GetDefinitionsVersionRequest";
pub(crate) const STARS: &str = "eve_public.sovereignty.resource.star.api.GetAllConfigurationsRequest";
pub(crate) const HUB: &str = "eve_public.sovereignty.hub.api.GetResourcesRequest";
const SUPPORTED: &[&str] = &[PLANETS, VERSION, STARS, HUB];
pub(crate) fn supported(name: &str) -> bool { SUPPORTED.contains(&name) }
fn refusal(code: FailureCode) -> GatewayError { GatewayError::refusal(code) }
fn fault(error: impl std::fmt::Display) -> GatewayError { GatewayError::Internal(anyhow::anyhow!("{error}")) }
fn call_error(error: infinity_service::call::CallError) -> GatewayError {
    match error {
        infinity_service::call::CallError::Internal(error) => GatewayError::Internal(error),
        infinity_service::call::CallError::User { .. } => refusal(FailureCode::PreconditionFailed),
    }
}

pub(super) fn validate() -> anyhow::Result<()> {
    for &name in SUPPORTED { crate::lua::content::protocol::gateway::descriptors(name)?; }
    for (name, fields) in [
        ("eve_public.sovereignty.resource.planet.Definition", &["power", "workforce"][..]),
        ("eve_public.sovereignty.resource.star.Configuration", &["power"][..]),
        ("eve_public.sovereignty.hub.api.GetResourcesResponse.Power", &["available", "allocated", "local_harvest"][..]),
        ("eve_public.sovereignty.hub.api.GetResourcesResponse.Workforce", &["available", "allocated", "local_harvest"][..]),
        ("eve_public.sovereignty.hub.Identifier", &["sequential"][..]),
    ] {
        let descriptor = message::message(name).ok_or_else(|| anyhow::anyhow!("missing {name}"))?;
        for field in fields { anyhow::ensure!(descriptor.get_field_by_name(field).is_some_and(|f| f.kind() == prost_reflect::Kind::Uint64), "invalid resource uint64 field"); }
    }
    let reagent = message::message("eve_public.sovereignty.resource.planet.reagent.Definition").ok_or_else(|| anyhow::anyhow!("missing reagent descriptor"))?;
    for field in ["amount_per_cycle", "secured_percentage", "secured_capacity", "unsecured_capacity"] {
        anyhow::ensure!(reagent.get_field_by_name(field).is_some_and(|f| f.kind() == prost_reflect::Kind::Uint32), "invalid reagent uint32 field");
    }
    let request = message::message(PLANETS).ok_or_else(|| anyhow::anyhow!("missing resource request"))?;
    for field in ["known_version", "no_known_version"] {
        anyhow::ensure!(request.get_field_by_name(field).and_then(|f| f.containing_oneof()).is_some_and(|oneof| oneof.name() == "version"), "invalid resource version oneof");
    }
    Ok(())
}
fn version(definitions: &Definitions) -> anyhow::Result<DynamicMessage> {
    let mut result = message::named("eve_public.semanticversion.Specification")?;
    for (name, value) in [("major", definitions.major), ("minor", definitions.minor), ("patch", definitions.patch)] { set(&mut result, name, Value::U32(value))?; }
    set(&mut result, "build_tags", Value::List(vec![Value::String(definitions.digest.clone())]))?;
    Ok(result)
}
/// Compare semantic fields, not DynamicMessage storage: decoding omits proto3
/// default scalar fields that an authored message may explicitly contain.
fn version_identity(value: &DynamicMessage) -> Result<String, GatewayError> {
    let numbers = ["major", "minor", "patch"].map(|field| value.get_field_by_name(field).and_then(|v| v.as_u32()));
    let [Some(major), Some(minor), Some(patch)] = numbers else { return Err(refusal(FailureCode::BadRequest)); };
    let strings = |field| -> Result<Vec<String>, GatewayError> {
        let value = value.get_field_by_name(field).ok_or_else(|| refusal(FailureCode::BadRequest))?;
        value.as_list().ok_or_else(|| refusal(FailureCode::BadRequest))?.iter()
            .map(|v| v.as_str().map(str::to_owned).ok_or_else(|| refusal(FailureCode::BadRequest))).collect()
    };
    serde_json::to_string(&(major, minor, patch, strings("prerelease_tags")?, strings("build_tags")?)).map_err(fault)
}
fn retained_error(error: infinity_service::call::CallError) -> GatewayError {
    if matches!(&error, infinity_service::call::CallError::Internal(error) if error.downcast_ref::<lua::reload::MissingRetainedPackage>().is_some()) {
        refusal(FailureCode::NotFound)
    } else { call_error(error) }
}
fn definitions(policy: &lua::content::PinnedPolicy) -> Result<Arc<Definitions>, GatewayError> {
    policy.sov_infrastructure().cloned().ok_or_else(|| fault("invalid resource package"))
}
fn number(message: &DynamicMessage, name: &str) -> Result<i64, GatewayError> {
    message.get_field_by_name(name).and_then(|v| v.as_u64()).and_then(|v| i64::try_from(v).ok()).filter(|v| *v > 0).ok_or_else(|| refusal(FailureCode::BadRequest))
}
fn planet_response(name: &str, definitions: &Definitions) -> anyhow::Result<DynamicMessage> {
    let mut response = message::response_for(name)?;
    let mut planets = Vec::with_capacity(definitions.resources.planets.len());
    for row in &definitions.resources.planets {
        let mut planet = child(&response.descriptor(), "definitions")?;
        sequential(&mut planet, "planet", u64::try_from(row.planet)?)?;
        set(&mut planet, "power", Value::U64(u64::try_from(row.power)?))?;
        set(&mut planet, "workforce", Value::U64(u64::try_from(row.workforce)?))?;
        let mut reagents = Vec::with_capacity(row.reagents.len());
        for row in &row.reagents {
            let mut reagent = child(&planet.descriptor(), "reagent_definitions")?;
            sequential(&mut reagent, "reagent_type", u64::try_from(row.type_id)?)?;
            let mut definition = child(&reagent.descriptor(), "definition")?;
            for (field, value) in [("amount_per_cycle", row.amount_per_cycle), ("secured_capacity", row.secured_capacity), ("unsecured_capacity", row.unsecured_capacity), ("secured_percentage", row.secured_percentage)] {
                set(&mut definition, field, Value::U32(u32::try_from(value)?))?;
            }
            let mut duration = child(&definition.descriptor(), "cycle_period")?;
            set(&mut duration, "seconds", Value::I64(row.cycle_period))?;
            nested(&mut definition, "cycle_period", duration)?;
            nested(&mut reagent, "definition", definition)?;
            reagents.push(Value::Message(reagent));
        }
        set(&mut planet, "reagent_definitions", Value::List(reagents))?;
        planets.push(Value::Message(planet));
    }
    set(&mut response, "definitions", Value::List(planets))?;
    if name == PLANETS { nested(&mut response, "version", version(definitions)?)?; }
    Ok(response)
}
fn stars_response(definitions: &Definitions) -> anyhow::Result<DynamicMessage> {
    let mut response = message::response_for(STARS)?;
    let mut stars = Vec::with_capacity(definitions.resources.stars.len());
    for row in &definitions.resources.stars {
        let mut star = child(&response.descriptor(), "configurations")?;
        sequential(&mut star, "star", u64::try_from(row.star)?)?;
        set(&mut star, "power", Value::U64(u64::try_from(row.power)?))?;
        stars.push(Value::Message(star));
    }
    set(&mut response, "configurations", Value::List(stars))?;
    Ok(response)
}
async fn hub_response(db: &crate::db::Db, sde: &infinity_sde::Sde, character: i64, hub: i64, definitions: &Definitions) -> Result<DynamicMessage, GatewayError> {
    let structure = structures::read(db, hub).await?.ok_or_else(|| refusal(FailureCode::NotFound))?;
    let snapshot = structures::snapshots(db, Some(structure.system_id), None).await?.into_iter()
        .find(|row| row.structure.item_id == hub).ok_or_else(|| refusal(FailureCode::NotFound))?;
    let authority = roles::authority(db, character).await?.ok_or_else(|| refusal(FailureCode::Forbidden))?;
    if !authority.live || snapshot.system.claim_corporation_id != Some(authority.corporation) || snapshot.owner_id != authority.corporation || snapshot.system.alliance_id.is_none() {
        return Err(refusal(FailureCode::Forbidden));
    }
    let alliance = infinity_storage::dao::alliances::live_corporation_alliances(db, &[authority.corporation]).await?.into_iter().next().and_then(|row| row.alliance_id);
    if alliance.is_none() || alliance != snapshot.system.alliance_id { return Err(refusal(FailureCode::Forbidden)); }
    let power = sde.map.celestials(snapshot.system.system_id).find_map(|celestial| {
        definitions.resources.stars.binary_search_by_key(&celestial.item_id, |row| row.star).ok().map(|index| definitions.resources.stars[index].power)
    }).ok_or_else(|| fault("missing system star resource"))?;
    let (planet_power, workforce) = crate::services::skyhooks::queries::local_harvest(db, snapshot.system.system_id, definitions).await.map_err(call_error)?;
    let power = power.checked_add(planet_power).ok_or_else(|| fault("local resource overflow"))?;
    let (_, state) = crate::services::workforce::network::read(db, &snapshot).await.map_err(call_error)?;
    let available = match state {
        crate::services::workforce::model::State::Import { sources } =>
            sources.into_iter().try_fold(workforce, |total, (_, amount)| total.checked_add(amount)).ok_or_else(|| fault("workforce resource overflow"))?,
        crate::services::workforce::model::State::Export { amount, .. } => workforce.saturating_sub(amount),
        _ => workforce,
    };
    let allocation = infinity_storage::dao::sov_upgrades::read(db, hub).await?;
    let power_allocated = allocation.as_ref().map_or(0, |row| row.power_allocated);
    let workforce_allocated = allocation.as_ref().map_or(0, |row| row.workforce_allocated);
    let mut response = message::response_for(HUB).map_err(fault)?;
    fill_resources(&mut response,
        ResourceProjection { local_harvest: power, available: power, allocated: power_allocated },
        ResourceProjection { local_harvest: workforce, available, allocated: workforce_allocated }).map_err(fault)?;
    Ok(response)
}

/// Wire projection of committed resource facts, not a second allocation model.
#[derive(Clone, Copy)]
pub(crate) struct ResourceProjection { pub local_harvest: i64, pub available: i64, pub allocated: i64 }
fn fill_resources(message: &mut DynamicMessage, power: ResourceProjection, workforce: ResourceProjection) -> anyhow::Result<()> {
    for (field, values) in [("power", power), ("workforce", workforce)] {
        let mut resource = child(&message.descriptor(), field)?;
        for (name, value) in [("available", values.available), ("allocated", values.allocated), ("local_harvest", values.local_harvest)] {
            set(&mut resource, name, Value::U64(u64::try_from(value)?))?;
        }
        nested(message, field, resource)?;
    }
    Ok(())
}
pub(crate) fn resources_simulated(target: infinity_wire::protocol::target_group::Target, hub: i64, system: i64, power: ResourceProjection, workforce: ResourceProjection) -> anyhow::Result<super::notices::GatewayNotice> {
    let mut notice = message::named("eve_public.sovereignty.hub.api.ResourcesSimulatedNotice")?;
    sequential(&mut notice, "hub", u64::try_from(hub)?)?;
    sequential(&mut notice, "solar_system", u64::try_from(system)?)?;
    fill_resources(&mut notice, power, workforce)?;
    super::notices::GatewayNotice::new(target, &notice).map_err(|error| anyhow::anyhow!("resource notice: {error:?}"))
}

pub(super) async fn handle(ctx: &HandlerContext<'_>, world: &Arc<crate::space::World>, name: &str, request: &DynamicMessage) -> Result<DynamicMessage, GatewayError> {
    let user = ctx.require_user()?;
    let identity = ctx.require_character()?;
    let current = if lua::enabled() { Some(lua::content_policy(NAMESPACE).map_err(call_error)?) } else { None };
    let current_definitions = match &current { Some(pin) => definitions(pin)?, None => lua::current_sov_resources().map_err(call_error)? };
    let mut selected = current_definitions.clone();
    if name == PLANETS {
        if request.has_field_by_name("known_version") {
            let requested = message::msg_field(request, "known_version").ok_or_else(|| refusal(FailureCode::BadRequest))?;
            let current_identity = version_identity(&version(&current_definitions).map_err(fault)?)?;
            let requested_identity = version_identity(&requested)?;
            let selection = match &current {
                Some(pin) => pin.select_resource_version(&current_identity, &requested_identity, false).map_err(call_error)?,
                None => if current_identity == requested_identity { "unchanged" } else { "current" }.into(),
            };
            if selection == "unchanged" { return Err(refusal(FailureCode::NotModified)); }
            if selection != "current" { return Err(fault("invalid current resource selection")); }
        } else if !request.has_field_by_name("no_known_version") { return Err(refusal(FailureCode::BadRequest)); }
    } else if name == VERSION {
        if !request.has_field_by_name("version") { return Err(refusal(FailureCode::BadRequest)); }
        let requested = message::msg_field(request, "version").ok_or_else(|| refusal(FailureCode::BadRequest))?;
        let requested_identity = version_identity(&requested)?;
        let current_identity = version_identity(&version(&current_definitions).map_err(fault)?)?;
        let selection = match &current {
            Some(pin) => pin.select_resource_version(&current_identity, &requested_identity, true).map_err(call_error)?,
            None => if current_identity == requested_identity { "current" } else { "retained" }.into(),
        };
        if selection == "current" && requested_identity != current_identity { return Err(refusal(FailureCode::NotFound)); }
        if selection == "retained" {
            let tags = requested.get_field_by_name("build_tags").ok_or_else(|| refusal(FailureCode::BadRequest))?;
            let digest = tags.as_list().filter(|v| v.len() == 1).and_then(|v| v[0].as_str()).filter(|v| v.len() == 64 && v.bytes().all(|b| b.is_ascii_hexdigit())).ok_or_else(|| refusal(FailureCode::NotFound))?;
            let public_version = ["major", "minor", "patch"].map(|field| requested.get_field_by_name(field).and_then(|value| value.as_u32()).unwrap_or_default());
            selected = lua::retained_sov_resources(&format!("{}.{}.{}/{digest}", public_version[0], public_version[1], public_version[2])).map_err(retained_error)?;
            if requested_identity != version_identity(&version(&selected).map_err(fault)?)? { return Err(refusal(FailureCode::NotFound)); }
        }
        else if selection != "current" { return Err(fault("invalid historical resource selection")); }
    }
    let definitions = selected;
    let hub = if name == HUB { Some(number(&message::msg_field(request, "hub").ok_or_else(|| refusal(FailureCode::BadRequest))?, "sequential")?) } else { None };
    let db = ctx.db.clone();
    let world = world.clone();
    let character = identity.char_id;
    let name_owned = SUPPORTED.iter().copied().find(|value| *value == name).ok_or_else(|| refusal(FailureCode::BadRequest))?;
    let operation: GatewayOperation = Box::new(move || Box::pin(async move {
        if let Some(hub) = hub { hub_response(&db, world.sde(), character, hub, &definitions).await }
        else if name_owned == STARS { stars_response(&definitions).map_err(fault) }
        else { planet_response(name_owned, &definitions).map_err(fault) }
    }));
    if let Some(current) = current {
        current.resource_gateway(name, request, GatewayInvocationIdentity { user_id: Some(user), character_id: Some(character), correlation_uuid: None }, operation).await
    } else {
        // Persisted assets retain real read access when executable content is off.
        operation().await
    }
}

#[cfg(all(test, feature = "tests-gateway"))]
pub(crate) mod tests;
