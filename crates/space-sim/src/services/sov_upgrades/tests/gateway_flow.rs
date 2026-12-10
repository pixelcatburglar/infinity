//! Real upgrade/fuel gateway flow over the shared sovereignty integration scene.
//! Exercises the upgrade and fuel messengers, hub upgrade parsers and resource
//! notice consumer using committed game items, ACLs and active skyhook resources.
//! No packets or business outcomes are synthesized; the optional capture is the
//! production gateway/Outbox byte stream for the original-bytecode consumer.
use std::sync::Arc;
use infinity_core::consts::{FLAG_CARGO, FILETIME_HOUR};
use infinity_storage::dao::{items::{self, loading::ItemQuery}, sov_upgrades as dao};
use prost::Message;
use prost_reflect::{DynamicMessage, ReflectMessage, Value as PV};
use serde_json::{json, Map, Value};
use crate::{gateway::{self, message}, services::{sov_upgrades::{self as service, model::{Resources, ONLINE, OFFLINE, LOW}}, skyhooks}};
use super::{fixture::Fixture, skyhook_fixture, upgrade_fixture};

const UPGRADE_API: &str = "eve_public.sovereignty.hub.upgrade.api";
const FUEL_API: &str = "eve_public.sovereignty.hub.fuel.api";

fn resources(f: &Fixture) -> Resources {
    Resources { db: f.resources.db.clone(), sde: f.resources.sde.clone(), world: f.resources.world.clone() }
}
fn request(api: &str, operation: &str, hub: Option<i64>) -> DynamicMessage {
    let mut result = message::named(&format!("{api}.{operation}Request")).unwrap();
    if let Some(hub) = hub { message::sequential(&mut result, "hub", hub.try_into().unwrap()).unwrap(); }
    result
}
fn configuration(hub: i64, type_id: i32, online: bool, new: &[i64]) -> DynamicMessage {
    let mut result = request(UPGRADE_API, "ProcessConfiguration", Some(hub));
    let mut entry = message::child(&result.descriptor(), "configuration").unwrap();
    message::sequential(&mut entry, "upgrade_type", type_id.try_into().unwrap()).unwrap();
    message::set(&mut entry, "online", PV::Bool(online)).unwrap();
    message::set(&mut result, "configuration", PV::List(vec![PV::Message(entry)])).unwrap();
    let sources = new.iter().map(|id| {
        message::identifier(&result.descriptor(), "new_upgrades", PV::U64((*id).try_into().unwrap())).unwrap()
    }).map(PV::Message).collect();
    message::set(&mut result, "new_upgrades", PV::List(sources)).unwrap();
    result
}
fn add(hub: i64, item: i64, amount: i64) -> DynamicMessage {
    let mut result = request(FUEL_API, "Add", Some(hub));
    message::sequential(&mut result, "fuel_item", item.try_into().unwrap()).unwrap();
    // The public API amount is uint32, unlike the service's signed quantity.
    message::set(&mut result, "amount", PV::U32(amount.try_into().unwrap())).unwrap();
    result
}
fn uninstall(hub: i64, type_id: i32) -> DynamicMessage {
    let mut result = request(UPGRADE_API, "Uninstall", None);
    let mut identifier = message::child(&result.descriptor(), "upgrade").unwrap();
    message::sequential(&mut identifier, "hub", hub.try_into().unwrap()).unwrap();
    message::sequential(&mut identifier, "upgrade_type", type_id.try_into().unwrap()).unwrap();
    message::nested(&mut result, "upgrade", identifier).unwrap();
    result
}
fn child(value: &DynamicMessage, field: &str) -> DynamicMessage {
    value.get_field_by_name(field).unwrap().as_message().unwrap().clone()
}
fn integer(value: &DynamicMessage, field: &str) -> i64 {
    let scalar = value.get_field_by_name(field).unwrap();
    scalar.as_i64().or_else(|| scalar.as_u64().and_then(|v| v.try_into().ok()))
        .or_else(|| scalar.as_u32().map(i64::from)).unwrap()
}
fn power_state(response: &DynamicMessage) -> i32 {
    let hub = child(response, "hub_upgrades");
    let upgrades = hub.get_field_by_name("upgrades").unwrap();
    let upgrades = upgrades.as_list().unwrap();
    assert_eq!(upgrades.len(), 1);
    child(upgrades[0].as_message().unwrap(), "attributes").get_field_by_name("power_state").unwrap().as_enum_number().unwrap()
}
struct Capture { packets: Map<String, Value> }
impl Capture {
    fn new() -> Self { Self { packets: Map::new() } }
    async fn send(&mut self, f: &Fixture, gateway: &gateway::Gateway, req: DynamicMessage, pilot: usize, label: Option<&str>, status: u32) -> Option<DynamicMessage> {
        let name = req.descriptor().full_name().to_owned();
        let response = gateway::sov_resources::tests::send(gateway, &req, f.ids.account, f.ids.characters[pilot]).await;
        assert_eq!(response.status_code, status, "{name}: {}", response.status_message);
        let payload = response.payload.as_ref();
        if let Some(label) = label {
            let payload = payload.expect("captured successful response payload");
            self.packets.insert(label.into(), json!({"type":payload.type_url.rsplit('/').next().unwrap(),
                "bytes":payload.value,"request_type":name,"request_bytes":req.encode_to_vec(),"status":response.status_code}));
        }
        if status != 200 { return None; }
        payload.map(|p| DynamicMessage::decode(message::response_for(&name).unwrap().descriptor(), p.value.as_slice()).unwrap())
    }
    fn drain(&mut self, rx: &mut tokio::sync::mpsc::Receiver<bytes::Bytes>, character: i64) {
        while let Ok(frame) = rx.try_recv() {
            let (envelope, decoded) = gateway::tests::decode_notice(&frame);
            let name = decoded.descriptor().full_name().to_owned();
            let label = match name.as_str() {
                "eve_public.sovereignty.hub.upgrade.api.HubUpgradesConfiguredNotice" => "configured_notice",
                "eve_public.sovereignty.hub.upgrade.api.HubUpgradesSimulatedNotice" => "simulated_notice",
                "eve_public.sovereignty.hub.api.ResourcesSimulatedNotice" => "resources_notice",
                _ => continue,
            };
            let payload = envelope.payload.as_ref().unwrap();
            assert_eq!(envelope.target_group.as_ref().and_then(|g| g.target.as_ref()),
                Some(&infinity_wire::protocol::target_group::Target::Character(character.try_into().unwrap())),
                "upgrade and resource notices must target the authorized private recipient");
            self.packets.insert(label.into(), json!({"type":name,"bytes":payload.value,"notice_bytes":envelope.encode_to_vec()}));
        }
    }
    fn save(&self, expected: Value) {
        for label in ["definitions", "configured_response", "hub_get", "fuel_get", "fuel_add", "uninstall", "configured_notice", "simulated_notice", "resources_notice"] {
            assert!(self.packets.contains_key(label), "missing actual production packet {label}");
        }
        if let Some(path) = std::env::var_os("SOV_UPGRADES_CAPTURE") {
            let capture = json!({"schema":"sov-upgrades-production-capture-v1","fixture":"real-gateway-player-flow",
                "gateway_source_sha256":infinity_core::hash::sha256_hex(include_bytes!("../../../gateway/sov_upgrades.rs")),
                "wire_source_sha256":infinity_core::hash::sha256_hex(include_bytes!("../../../gateway/sov_upgrades/wire.rs")),
                "fuel_source_sha256":infinity_core::hash::sha256_hex(include_bytes!("../../../gateway/sov_fuel.rs")),
                "expected":expected,"packets":self.packets});
            std::fs::write(path, serde_json::to_vec_pretty(&capture).unwrap()).unwrap();
        }
    }
}
async fn item(f: &Fixture, id: i64) -> Vec<items::loading::GameItem> {
    items::loading::load_items(&f.resources.db, ItemQuery::Id(id)).await.unwrap()
}
async fn fuel(f: &Fixture, hub: i64, type_id: i32) -> (dao::Infrastructure, dao::Fuel) {
    (dao::read(&f.resources.db, hub).await.unwrap().unwrap(), dao::fuels(&f.resources.db, hub).await.unwrap().into_iter().find(|r| r.type_id == type_id).unwrap())
}
fn credit(row: &dao::Fuel) -> i128 { i128::from(row.amount) * i128::from(FILETIME_HOUR) - i128::from(row.debt) }
async fn orbital(f: &Fixture, gateway: &gateway::Gateway, capture: &mut Capture, item: i64, active: bool) {
    let name = if active { "Activate" } else { "Deactivate" };
    let mut req = message::named(&format!("eve_public.sovereignty.skyhook.api.{name}Request")).unwrap();
    message::sequential(&mut req, "skyhook", item.try_into().unwrap()).unwrap();
    capture.send(f, gateway, req, 0, None, 200).await;
    let row = infinity_storage::dao::skyhooks::read(&f.resources.db, item).await.unwrap().unwrap();
    assert_eq!(row.active, active);
    assert!(row.activation_at.is_none(), "an already-deployed orbital toggles without a new deployment timer");
}

async fn site_barrier(f: &Fixture, hub: i64, type_id: i32) -> Vec<dao::sites::Clock> {
    // Execute the real persisted future job with the handler's actual wall
    // clock. Awaiting its transaction/publication and an actor mailbox roundtrip
    // makes absence meaningful, rather than querying ahead of deferred work.
    let job = infinity_storage::dao::jobs::lock_job(&f.resources.db, &format!("sov-upgrade:sites:{hub}")).await.unwrap().unwrap();
    assert!(job.due_at > infinity_core::time::filetime_now());
    let registration = crate::services::exploration::upgrades::registration();
    (registration.handler)(f.resources.db.clone(), f.resources.world.clone(), job).await.unwrap();
    f.resources.world.with(f.ids.systems[0], |_| ()).await.unwrap();
    let clocks: Vec<_> = dao::sites::list(&f.resources.db, hub).await.unwrap().into_iter().filter(|clock| clock.type_id == type_id).collect();
    assert!(clocks.iter().all(|clock| clock.site_id.is_none() && clock.spawned_at.is_none() && clock.ordinal == 0));
    assert!(infinity_storage::dao::jobs::sov_upgrades::for_source(&f.resources.db, hub).await.unwrap().is_empty(),
        "no actual source site or its lifetime job exists before the first deadline");
    clocks
}

pub(super) async fn run(f: &Fixture) {
    let system = f.ids.systems[0];
    let (hub, orbital_item) = upgrade_fixture::claimed_capacity(f).await;
    let pin = crate::lua::content_policy("sov_upgrades").unwrap();
    let definitions = pin.sov_upgrades().unwrap();
    let resource_defs = skyhooks::production::current().unwrap();
    let (harvest_power, harvest_workforce) = skyhooks::queries::local_harvest(&f.resources.db, system, &resource_defs).await.unwrap();
    let star_power = f.resources.sde.map.celestials(system).find_map(|c| resource_defs.resources.stars.iter().find(|s| s.star == c.item_id).map(|s| s.power)).unwrap();
    let definition = definitions.upgrades.iter().filter(|d| d.fuel.len() == 1 && d.fuel[0].per_hour > 0 && d.fuel[0].startup > 0
        && d.workforce_required > 0 && d.workforce_required <= harvest_workforce && d.power_required <= star_power + harvest_power)
        .min_by_key(|d| (d.workforce_required, d.power_required, d.type_id)).expect("real local harvest must support a fuel-burning workforce upgrade");
    let site_definition = definitions.upgrades.iter().filter(|d| d.type_id != definition.type_id
        && d.power_required <= star_power + harvest_power && d.workforce_required <= harvest_workforce
        && d.effects.iter().any(|effect| matches!(effect, crate::lua::content::sov_upgrades::Effect::Site { first_spawn_seconds, count, .. } if *first_spawn_seconds > 0 && *count > 0)
            && crate::services::exploration::upgrades::tests::applicable(&f.resources.sde, definitions, system, effect)))
        .min_by_key(|d| (d.workforce_required, d.power_required, d.type_id))
        .expect("real budget must support a distinct applicable delayed site upgrade").clone();
    let type_id = definition.type_id;
    let requirement = &definition.fuel[0];
    let fuel_type = requirement.type_id;
    let deposit = requirement.startup * 4 + requirement.per_hour;
    // Lawful initial personal cargo and ACL prerequisites, before the first player operation.
    let recorder = f.access_group_recorder();
    let (source, stock, acl, site_source, site_fuel) = f.resources.db.transaction(|tx, _: &mut ()| {
        let recorder = recorder.clone(); let ids = f.ids;
        let site_definition = site_definition.clone();
        Box::pin(async move {
            let source = items::transfers::insert(tx, type_id, ids.characters[0], ids.ships[0], FLAG_CARGO, 1).await?;
            let stock = items::transfers::insert(tx, fuel_type, ids.characters[1], ids.ships[1], FLAG_CARGO, deposit + 4).await?;
            let site_source = items::transfers::insert(tx, site_definition.type_id, ids.characters[0], ids.ships[0], FLAG_CARGO, 1).await?;
            let mut site_fuel = Vec::new();
            for fuel in &site_definition.fuel {
                let amount = fuel.startup * 4 + fuel.per_hour;
                if amount > 0 {
                    let item = items::transfers::insert(tx, fuel.type_id, ids.characters[0], ids.ships[0], FLAG_CARGO, amount).await?;
                    site_fuel.push((item, amount));
                }
            }
            let acl = infinity_storage::dao::access_groups::create(tx, ids.characters[0], "hub-fuel-flow", "").await?;
            infinity_storage::dao::access_groups::set_member(tx, acl.group_id, ids.characters[0], infinity_social::access_groups::ADMIN).await?;
            infinity_storage::dao::access_groups::set_member(tx, acl.group_id, ids.characters[1], infinity_social::access_groups::MEMBER).await?;
            recorder(acl.group_id)?;
            Ok::<_, infinity_storage::Error>((source, stock, acl.group_id, site_source, site_fuel))
        })
    }, |value, ()| async move { Ok(value) }).await.unwrap();
    let position = super::fixture::star_position(&f.resources.sde, system);
    f.install_pilot_in_system(0, system, position).await;
    f.install_pilot_in_system(1, system, position).await;
    let _online = [skyhook_fixture::online(f, 0), skyhook_fixture::online(f, 1), skyhook_fixture::online(f, 2)];
    let gateway = gateway::Gateway::new(f.resources.db.clone(), f.resources.world.clone(), Arc::new(infinity_config::Config::default()));
    let mut stream = gateway::tests::notice_stream(&f.resources.world, [9; 16], f.ids.characters[0], 4096);
    let mut capture = Capture::new();
    capture.send(f, &gateway, request(UPGRADE_API, "GetDefinitions", None), 0, Some("definitions"), 200).await;
    service::fuel::set_access_group(resources(f), f.identity(0), system, Some(acl)).await.unwrap();
    assert_eq!(service::fuel::get_access_group(resources(f), f.identity(0), system).await.unwrap(), Some(acl));
    assert!(service::fuel::is_on_local_access_group(resources(f), f.identity(1)).await.unwrap());
    capture.send(f, &gateway, add(hub, stock, deposit), 1, Some("fuel_add"), 200).await;
    assert_eq!(item(f, stock).await[0].quantity, 4);
    let configured = capture.send(f, &gateway, configuration(hub, type_id, true, &[source]), 0, Some("configured_response"), 200).await.unwrap();
    assert_eq!(power_state(&configured), ONLINE);
    let configured_fuel = fuel(f, hub, fuel_type).await;
    assert_eq!(configured_fuel.1.amount, deposit - requirement.startup);
    assert!(item(f, source).await.is_empty(), "installation consumed the real cargo unit");
    let installed = dao::upgrades(&f.resources.db, hub).await.unwrap();
    assert_eq!(installed.len(), 1);
    let installed_item = installed[0].item;
    let asset = item(f, installed_item).await;
    assert_eq!((asset[0].owner_id, asset[0].location_id, asset[0].quantity), (f.ids.corps[0], hub, 1));
    let state = capture.send(f, &gateway, request(UPGRADE_API, "GetHubUpgrades", Some(hub)), 0, Some("hub_get"), 200).await.unwrap();
    assert_eq!(power_state(&state), ONLINE);
    let projection = capture.send(f, &gateway, request(FUEL_API, "Get", Some(hub)), 0, Some("fuel_get"), 200).await.unwrap();
    let fuels = projection.get_field_by_name("fuels").unwrap();
    let projected = fuels.as_list().unwrap().iter().map(|v| v.as_message().unwrap()).find(|v| integer(&child(v, "fuel_type"), "sequential") == i64::from(fuel_type)).unwrap();
    let (initial, initial_fuel) = fuel(f, hub, fuel_type).await;
    assert_eq!(credit(&initial_fuel), credit(&configured_fuel.1)
        - i128::from(initial.settled_at - configured_fuel.0.settled_at) * i128::from(requirement.per_hour));
    assert_eq!(initial_fuel.rate, requirement.per_hour);
    assert_eq!((initial.power_allocated, initial.workforce_allocated), (definition.power_required, definition.workforce_required));
    let budget = capture.send(f, &gateway, request("eve_public.sovereignty.hub.api", "GetResources", Some(hub)), 0, None, 200).await.unwrap();
    assert_eq!(integer(&child(&budget, "power"), "allocated"), definition.power_required);
    assert_eq!(integer(&child(&budget, "workforce"), "allocated"), definition.workforce_required);
    capture.drain(&mut stream.rx, f.ids.characters[0]);
    let expected = json!({"hub":hub,"type_id":type_id,"fuel_type":fuel_type,"amount":integer(projected,"amount"),
        "burned_per_hour":integer(projected,"burned_per_hour"),"power_state":ONLINE,"last_updated":initial.settled_at});

    // Both Get and Add preserve the exact fixed-point debt of the same segment.
    let mut previous = (initial, initial_fuel);
    for _ in 0..2 {
        capture.send(f, &gateway, request(FUEL_API, "Get", Some(hub)), 1, None, 200).await;
        capture.send(f, &gateway, add(hub, stock, 1), 1, None, 200).await;
        let next = fuel(f, hub, fuel_type).await;
        assert_eq!(next.1.rate, previous.1.rate);
        assert_eq!(credit(&next.1), credit(&previous.1) + i128::from(FILETIME_HOUR)
            - i128::from(next.0.settled_at - previous.0.settled_at) * i128::from(previous.1.rate));
        previous = next;
    }
    // Current ACL removal, not a stale session or a forged owner, revokes fueling.
    service::fuel::set_access_group(resources(f), f.identity(0), system, None).await.unwrap();
    assert!(!service::fuel::is_on_local_access_group(resources(f), f.identity(1)).await.unwrap());
    capture.send(f, &gateway, add(hub, stock, 1), 1, None, 403).await;
    capture.send(f, &gateway, request(FUEL_API, "Get", Some(hub)), 1, None, 403).await;
    assert_eq!(item(f, stock).await[0].quantity, 2);
    service::fuel::set_access_group(resources(f), f.identity(0), system, Some(acl)).await.unwrap();
    let before_refusal = fuel(f, hub, fuel_type).await;
    capture.send(f, &gateway, add(hub, stock, 3), 1, None, 403).await;
    assert_eq!(item(f, stock).await[0].quantity, 2);
    let after_refusal = fuel(f, hub, fuel_type).await;
    assert_eq!((after_refusal.1.amount, after_refusal.1.debt), (before_refusal.1.amount, before_refusal.1.debt));
    capture.send(f, &gateway, configuration(hub, type_id, false, &[]), 2, None, 403).await;

    // External capacity loss keeps paid startup; resumption never charges again.
    orbital(f, &gateway, &mut capture, orbital_item, false).await;
    let low = capture.send(f, &gateway, request(UPGRADE_API, "GetHubUpgrades", Some(hub)), 0, None, 200).await.unwrap();
    assert_eq!(power_state(&low), LOW);
    let paused = fuel(f, hub, fuel_type).await;
    assert_eq!(paused.1.rate, 0);
    orbital(f, &gateway, &mut capture, orbital_item, true).await;
    let activated_fuel = fuel(f, hub, fuel_type).await;
    assert_eq!(credit(&activated_fuel.1), credit(&paused.1));
    let resumed = capture.send(f, &gateway, request(UPGRADE_API, "GetHubUpgrades", Some(hub)), 0, None, 200).await.unwrap();
    assert_eq!(power_state(&resumed), ONLINE);
    let resumed_fuel = fuel(f, hub, fuel_type).await;
    assert_eq!(credit(&resumed_fuel.1), credit(&activated_fuel.1)
        - i128::from(resumed_fuel.0.settled_at - activated_fuel.0.settled_at) * i128::from(requirement.per_hour));
    let offline = capture.send(f, &gateway, configuration(hub, type_id, false, &[]), 0, None, 200).await.unwrap();
    assert_eq!(power_state(&offline), OFFLINE);
    let stopped = fuel(f, hub, fuel_type).await;
    let restarted = capture.send(f, &gateway, configuration(hub, type_id, true, &[]), 0, None, 200).await.unwrap();
    assert_eq!(power_state(&restarted), ONLINE);
    let restarted_fuel = fuel(f, hub, fuel_type).await;
    assert_eq!(credit(&restarted_fuel.1), credit(&stopped.1) - i128::from(requirement.startup) * i128::from(FILETIME_HOUR));

    capture.send(f, &gateway, uninstall(hub, type_id), 0, Some("uninstall"), 200).await;
    assert!(dao::upgrades(&f.resources.db, hub).await.unwrap().is_empty());
    assert!(item(f, installed_item).await.is_empty(), "uninstall destroys the actual installed asset");
    assert!(items::loading::load_items(&f.resources.db, ItemQuery::Owner(f.ids.characters[0])).await.unwrap().iter().all(|i| i.type_id != type_id), "uninstall never refunds personal cargo");
    let empty = capture.send(f, &gateway, request(UPGRADE_API, "GetHubUpgrades", Some(hub)), 0, None, 200).await.unwrap();
    assert!(child(&empty, "hub_upgrades").get_field_by_name("upgrades").unwrap().as_list().unwrap().is_empty());
    assert_eq!(fuel(f, hub, fuel_type).await.1.rate, 0);

    // A different, actually applicable site producer uses the now-free budget.
    // Its inventory was part of the initial lawful cargo, not a forged outcome.
    let baseline = infinity_storage::dao::exploration::sites(&f.resources.db, system).await.unwrap()
        .into_iter().map(|site| site.id).collect();
    for (item, amount) in site_fuel {
        capture.send(f, &gateway, add(hub, item, amount), 0, None, 200).await;
    }
    let onlined_at = infinity_core::time::filetime_now();
    let site_online = capture.send(f, &gateway, configuration(hub, site_definition.type_id, true, &[site_source]), 0, None, 200).await.unwrap();
    assert_eq!(power_state(&site_online), ONLINE);
    assert!(item(f, site_source).await.is_empty());
    let site_asset = dao::upgrades(&f.resources.db, hub).await.unwrap()[0].item;
    let clocks = site_barrier(f, hub, site_definition.type_id).await;
    assert!(!clocks.is_empty(), "real site producer must create durable source slots");
    for clock in &clocks {
        let crate::lua::content::sov_upgrades::Effect::Site { first_spawn_seconds, .. } =
            &site_definition.effects[usize::try_from(clock.effect_index).unwrap()] else { panic!("site clock must name its retained site effect") };
        assert!(clock.eligible);
        assert!(clock.next_spawn_at >= onlined_at + infinity_core::time::filetime_ticks_from_seconds(*first_spawn_seconds));
        assert!(clock.next_spawn_at > infinity_core::time::filetime_now());
        assert_eq!((clock.ordinal, clock.spawned_at, clock.site_id), (0, None, None));
    }
    for _ in 0..2 {
        let offline = capture.send(f, &gateway, configuration(hub, site_definition.type_id, false, &[]), 0, None, 200).await.unwrap();
        assert_eq!(power_state(&offline), OFFLINE);
        let stopped = dao::sites::list(&f.resources.db, hub).await.unwrap();
        assert!(stopped.iter().filter(|c| c.type_id == site_definition.type_id).all(|c| !c.eligible));
        let online = capture.send(f, &gateway, configuration(hub, site_definition.type_id, true, &[]), 0, None, 200).await.unwrap();
        assert_eq!(power_state(&online), ONLINE);
        let current = site_barrier(f, hub, site_definition.type_id).await;
        assert_eq!(current, clocks, "OFF/ON preserves source slot identity, first deadline and ordinal");
    }
    capture.send(f, &gateway, uninstall(hub, site_definition.type_id), 0, None, 200).await;
    assert!(item(f, site_asset).await.is_empty());
    assert!(dao::upgrades(&f.resources.db, hub).await.unwrap().is_empty());
    assert!(dao::sites::list(&f.resources.db, hub).await.unwrap().iter().all(|clock| !clock.eligible && clock.site_id.is_none()));
    crate::services::exploration::upgrades::tests::cleanup_generated(&f.resources.db, &f.resources.world, system, &baseline).await;
    capture.save(expected);
}
