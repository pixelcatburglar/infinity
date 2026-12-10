//! Isolated database rows and actor balls for effect regressions.
//! Refit scenarios start the real Lua host with required authored policies,
//! rather than unrelated gameplay scripts from the deployment configuration.
#[cfg(any(feature = "tests-effects", feature = "tests-combat", feature = "tests-content", feature = "tests-ships", feature = "tests-slash"))]
use crate::{db::Db, space::{Ball, WarpState, MODE_STOP}};
#[cfg(feature = "tests-effects")] use infinity_storage::Error;

#[cfg(feature = "tests-effects")]
#[allow(clippy::too_many_arguments)]
pub(in crate::services) async fn item(db: &Db, type_id: i32, owner: i64, location: i64, flag: i32, quantity: i64, singleton: bool, online: bool) -> Result<i64, Error> {
    Ok(db.query_one("INSERT INTO game.items (type_id,owner_id,location_id,flag_id,quantity,singleton,online) VALUES ($1,$2,$3,$4,$5,$6,$7) RETURNING item_id",
        &[&type_id, &owner, &location, &flag, &quantity, &singleton, &online]).await?.get("item_id"))
}

#[cfg(feature = "tests-effects")]
pub(super) async fn position(db: &Db, item: i64, system: i64, pos: [f64; 3]) -> Result<(), Error> {
    db.execute("UPDATE game.items SET location_id=$2,x=$3,y=$4,z=$5 WHERE item_id=$1", &[&item,&system,&pos[0],&pos[1],&pos[2]]).await?;
    Ok(())
}

#[cfg(any(feature = "tests-effects", feature = "tests-combat", feature = "tests-content", feature = "tests-ships", feature = "tests-slash"))]
pub(in crate::services) async fn admit(db: &Db, world: &std::sync::Arc<crate::space::World>, system: i64, ball: Ball) {
    let row = infinity_storage::dao::items::space_ships::FreeShip { item_id: ball.id, type_id: ball.type_id,
        owner_id: ball.owner_id, corporation_id: ball.corp_id, alliance_id: ball.alliance_id, pos: ball.pos };
    let mut prepared = match ball.char_id {
        Some(pilot) => crate::services::ship::balls::piloted(db, world.sde().clone(), &row, pilot, 0.0).await.expect("prepare pilot ship"),
        None => crate::services::ship::balls::unpiloted(db, world.sde().clone(), &row).await.expect("prepare free ship"),
    };
    prepared.ball = ball;
    world.system(system).await.expect("load system");
    world.with(system, move |s| prepared.install(s, |s, b| {
        if b.char_id.is_some() { s.add_ship(b); } else { s.add_persistent_ship(b); }
    })).await.expect("install prepared ship");
}
#[cfg(feature = "tests-effects")]
pub(in crate::services) async fn publish_fit(db: &Db, world: &std::sync::Arc<crate::space::World>, system: i64, owner: i64, ship: i64) {
    let fit = crate::services::fit::Fit::load_in_space(db, world, system, owner, ship).await.expect("load changed fit");
    assert!(crate::services::tests::fixture::publish_fitting(world, system, owner, ship, fit).await);
}

#[cfg(any(feature = "tests-effects", feature = "tests-combat", feature = "tests-social"))]
pub(in crate::services::effects) async fn capture_cycle(
    mut cycle: crate::services::effects::lifecycle::Cycle,
) -> crate::services::effects::lifecycle::Cycle {
    let world = cycle.cx.world.clone();
    let system = cycle.cx.system_id;
    world.with(system, move |s| {
        if cycle.source_membership.is_none() {
            cycle.source_membership = s.combat_membership_generation(cycle.cx.ship_id);
        }
        assert!(crate::services::effects::lifecycle::capture_cycle_inputs(s, &mut cycle)
            .expect("current resident cycle"));
        cycle
    }).await.expect("system actor stopped")
}
#[cfg(any(feature = "tests-effects", feature = "tests-social"))]
pub(in crate::services::effects) fn cycle(
    cx:&crate::services::combat::Ctx,module:i64,kind:i32,target:i64,
    effect:crate::services::effects::registry::Effect,
    generation:std::sync::Arc<std::sync::atomic::AtomicBool>,
) -> crate::services::effects::lifecycle::Cycle {
    use crate::services::effects::lifecycle::{ActivationOwner,Cycle,Module};
    Cycle{cx:cx.clone(),modules:vec![Module{id:module,type_id:kind,flag:infinity_core::consts::FLAG_HI_SLOT_FIRST}],presented_effect:effect.id,effect,
        target:Some(target),repeat:1,stop:generation.clone(),owner:ActivationOwner{master:module,generation,armed:true,combat_generations:Vec::new(),pending_combat:None,world:std::sync::Weak::new(),system:0},
        started:0,charge_type:None,cycles:0,duration_ms:1000.0,nominal_start:0,other:None,repair_amount:0.0,illegal:false,
        source_membership:None,target_type:None,inputs:Default::default()}
}
#[cfg(feature = "tests-social")]
pub(in crate::services) struct SalvageCycle {
    cycle:crate::services::effects::lifecycle::Cycle,
}
#[cfg(feature = "tests-social")]
impl SalvageCycle {
    pub(in crate::services) async fn capture(
        cx:&crate::services::combat::Ctx,module:i64,kind:i32,target:i64,
        effect:crate::services::effects::registry::Effect,
        generation:std::sync::Arc<std::sync::atomic::AtomicBool>,
    )->Self{
        Self{cycle:capture_cycle(cycle(cx,module,kind,target,effect,generation)).await}
    }
    pub(in crate::services) async fn finish(&mut self,cx:&crate::services::combat::Ctx)->Result<(),infinity_service::call::CallError>{
        super::super::salvage::end(cx,&mut self.cycle).await.map(|_|())
    }
}

#[cfg(any(feature = "tests-effects", feature = "tests-combat"))]
pub(in crate::services) fn bomb_types(sde: &infinity_sde::Sde) -> (i32, i32) {
    use infinity_core::consts::{CATEGORY_CHARGE, CATEGORY_MODULE, dogma::{ATTR_EXPLOSION_DELAY, ATTR_MAX_VELOCITY, ATTR_EMP_FIELD_RANGE}};
    let launcher = sde.types.iter().find(|t| t.category_id == Some(CATEGORY_MODULE) && t.group_id == Some(862)).expect("bomb launcher");
    let groups: Vec<_> = ["chargeGroup1", "chargeGroup2", "chargeGroup3", "chargeGroup4", "chargeGroup5"].iter()
        .flat_map(|name| sde.dogma.attributes_by_name(name)).filter_map(|a| launcher.attribute(a.attribute_id)).collect();
    let charge = sde.types.iter().find(|t| t.category_id == Some(CATEGORY_CHARGE)
        && t.group_id.is_some_and(|g| groups.contains(&f64::from(g)))
        && t.attribute(ATTR_EXPLOSION_DELAY).is_some_and(|v| v >= 3000.0 && v <= 12000.0)
        && t.attribute(ATTR_MAX_VELOCITY).is_some_and(|v| v > 0.0)
        && t.attribute(ATTR_EMP_FIELD_RANGE).is_some_and(|v| v > 0.0)
        && crate::services::combat::ATTR_DAMAGE.iter().any(|&a| t.attribute(a).is_some_and(|v| v > 0.0))).expect("compatible damaging bomb");
    (launcher.type_id, charge.type_id)
}

#[cfg(any(feature = "tests-effects", feature = "tests-combat"))]
pub(in crate::services) struct BombCycle { cx: crate::services::combat::Ctx, cycle: Option<crate::services::effects::lifecycle::Cycle> }

#[cfg(any(feature = "tests-effects", feature = "tests-combat"))]
impl BombCycle {
    pub(in crate::services) fn new(cx: crate::services::combat::Ctx, module_id: i64, weapon: i32, delay: f64) -> Self {
        use crate::services::combat::{self, ActiveModule};
        use crate::services::effects::lifecycle::{ActivationOwner, Cycle, Module, NativeCombatGeneration};
        use std::sync::{Arc, atomic::AtomicBool};
        let effect = crate::services::effects::registry::resolve(cx.world.sde(), infinity_core::consts::dogma::EFFECT_BOMB_LAUNCHING).expect("bomb effect");
        let generation = Arc::new(AtomicBool::new(false));
        {
            let mut state = combat::state();
            state.active.insert(module_id, ActiveModule { char_id: cx.char_id, stop: generation.clone(), forced_inactive: false });
            state.activation_generation.insert(module_id, generation.clone());
        }
        let cycle = Cycle { cx: cx.clone(), modules: vec![Module { id: module_id, type_id: weapon, flag: infinity_core::consts::FLAG_HI_SLOT_FIRST }],
            presented_effect: effect.id, effect, target: None, repeat: 1, stop: generation.clone(),
            owner: ActivationOwner { master: module_id, generation, armed: true,
                combat_generations: vec![NativeCombatGeneration { module_id, generation: crate::space::targeting::next_generation(), sequence: 0 }],
                pending_combat: None, world: Arc::downgrade(&cx.world), system: cx.system_id },
            started: 0, charge_type: None, cycles: 0, duration_ms: delay, nominal_start: 0, other: None, repair_amount: 0.0, illegal: false,
            source_membership: None, target_type: None, inputs: Default::default() };
        Self { cx, cycle: Some(cycle) }
    }

    pub(in crate::services) async fn start(&mut self) -> Result<(), infinity_service::call::CallError> {
        let mut cycle = capture_cycle(self.cycle.take().expect("bomb cycle")).await;
        let result = crate::services::effects::bombs::start(&self.cx, &mut cycle).await;
        self.cycle = Some(cycle);
        result.map(|_| ())
    }
}

#[cfg(feature = "tests-effects")]
pub(in crate::services::effects) async fn set_cycle_online(
    cycle: &crate::services::effects::lifecycle::Cycle, account: i64, online: bool,
) {
    let cx = &cycle.cx;
    let ball = cx.world.ball(cx.system_id, cx.ship_id).await.expect("source ball");
    let identity = infinity_service::identity::Identity { char_id: cx.char_id,
        ship_id: Some(cx.ship_id), corp_id: ball.corp_id, station_id: None,
        system_id: Some(cx.system_id) };
    crate::services::effects::online::set_online(&identity, &cx.db, &cx.world,
        cx.world.sde(), cx.notify.clone(), account, cx.ship_id, cycle.modules[0].id, online,
        |notification| crate::services::effects::online::dispatch_notification(
            notification, &cx.world, &cx.notify, Some(cx.char_id)))
        .await.expect("committed online mutation");
    cx.world.with(cx.system_id, |_| ()).await.expect("publication barrier");
}

#[cfg(any(feature = "tests-effects", feature = "tests-combat"))]
pub(in crate::services) async fn gm_value(
    client: &mut crate::client::Client, item: i64, attribute: i32, value: f64,
) {
    client.login.role = infinity_core::consts::GM_ROLES;
    let args = [marshal::Value::str(format!("/dogma {item} {attribute} {value}"))];
    let kwargs = marshal::Value::Dict(vec![]);
    let call = infinity_service::call::Call { request: None, service: "slash", method: "SlashCmd",
        args: &args, kwargs: &kwargs, bound: false, bind_params: None };
    crate::services::slash::dispatch(client, &call).await.expect("slash dispatch")
        .expect("committed dogma change");
}

#[cfg(any(feature = "tests-effects", feature = "tests-combat"))]
pub(in crate::services) fn due_fit(
    mut fit: crate::services::fit::Fit, sde: &infinity_sde::Sde,
    read: impl Fn(&crate::services::fit::Fit) -> f64,
) -> (crate::services::fit::Fit, f64, f64) {
    use crate::services::fit::character::{BrainInput, CharacterInputs};
    use infinity_storage::dao::{items::brain::BrainItem, skills::expert_systems::ExpertSystem};
    use infinity_core::consts::{CATEGORY_IMPLANT, GROUP_BOOSTER, FLAG_BOOSTER};
    let empty = CharacterInputs { at: 1, ..Default::default() };
    assert_eq!(fit.character_inputs().at, 0, "requires a new cold evaluation");
    let boosters = sde.types.iter().filter(|ty| ty.category_id == Some(CATEGORY_IMPLANT)
        && ty.group_id == Some(GROUP_BOOSTER)).map(|ty| CharacterInputs { at: 1, brain: vec![BrainInput {
            item: BrainItem { item_id: -1, type_id: ty.type_id, flag_id: FLAG_BOOSTER,
                slot: None, activated_at: Some(1), expires_at: Some(2),
                effect_ids: Some(ty.effects().iter().map(|effect| effect.effect_id).collect()) },
            overrides: Vec::new(),
        }], ..Default::default() });
    let experts = sde.expert_systems.iter().map(|definition| CharacterInputs {
        at: 1, installations: vec![ExpertSystem { character_id: 0,
            type_id: definition.type_id, installed_at: 1, expires_at: 2,
        }], ..Default::default() });
    for inputs in boosters.chain(experts) {
        fit.apply_character_inputs(&inputs);
        let active = read(&fit);
        fit.apply_character_inputs(&empty);
        let expired = read(&fit);
        if active.is_finite() && expired.is_finite() && active > 0.0 && expired > 0.0
            && (active - expired).abs() > active.abs().max(expired.abs()) * 1e-8 {
            fit.apply_character_inputs(&inputs);
            assert_eq!(fit.next_character_expiry(), Some(2));
            assert_eq!(read(&fit), active);
            return (fit, active, expired);
        }
    }
    panic!("SDE has no deadline input affecting the selected real consumer");
}

#[cfg(feature = "tests-effects")]
static CYCLE_EVENTS: std::sync::Mutex<Vec<(i64, crate::lua::events::ModuleCycleOutcome)>> = std::sync::Mutex::new(Vec::new());
#[cfg(feature = "tests-effects")]
fn record_cycle(event: &crate::lua::events::GameEvent) {
    if let crate::lua::events::GameEvent::ModuleCycleEnded { module_item_id, outcome, .. } = event {
        CYCLE_EVENTS.lock().unwrap().push((*module_item_id, *outcome));
    }
}
#[cfg(feature = "tests-effects")]
pub(in crate::services) fn cycle_observer(db: crate::db::Db) -> crate::db::Db {
    assert!(db.progress_registry().durable().is_empty(), "isolated fixture registry");
    db.with_progress_registry(crate::progress::Registry::new(vec![record_cycle], vec![]).unwrap())
}
#[cfg(feature = "tests-effects")]
pub(in crate::services) fn completed_cycles(module: i64) -> usize {
    CYCLE_EVENTS.lock().unwrap().iter().filter(|(id, outcome)| *id == module
        && *outcome == crate::lua::events::ModuleCycleOutcome::Completed).count()
}
#[cfg(feature = "tests-effects")]
pub(in crate::services) fn clear_cycles(module: i64) {
    CYCLE_EVENTS.lock().unwrap().retain(|(id, _)| *id != module);
}


#[cfg(feature = "tests-effects")]
pub(super) async fn admit_npc(world: &std::sync::Arc<crate::space::World>, system: i64, ball: Ball) {
    let id = ball.id;
    world.add_ship(system, ball).await.expect("add transient target");
    assert!(world.with(system, move |s| s.add_npc(id, crate::space::NpcBrain::new(None,
        crate::space::NpcConfig { fly_range: 1.0, aggro_range: 0.0, rate_of_fire_ms: 1e9,
            scan_resolution: 1.0, repairs: (0.0, 0.0, 1000.0) },
        std::sync::Arc::new(|_, _| Some(Box::pin(async {})))))).await.expect("admit transient target"));
}


#[cfg(any(feature = "tests-effects", feature = "tests-combat", feature = "tests-content", feature = "tests-ships", feature = "tests-slash"))]
pub(in crate::services) fn ball(id: i64, type_id: i32, owner: i64, pilot: Option<i64>, x: f64) -> Ball {
    Ball { id, type_id, owner_id: owner, corp_id: 1, alliance_id: -1, char_id: pilot,
        signature_radius: None, mode: MODE_STOP, radius: 1.0, mass: 1e6, max_vel: 0.0,
        agility: 1.0, speed_fraction: 0.0, pos: [x, 0.0, 0.0], vel: [0.0; 3], old_pos: [x, 0.0, 0.0],
        old_vel: [0.0; 3], segment_acceleration: None, goto: [0.0; 3], follow_id: 0,
        follow_range: 0.0, free: false, global: false, massive: false, interactive: false,
        warp: WarpState::default(), last_ms: 0, interpolation_anchor_ms: 0,
        effect_stamp: 0, cloak: 0, cloak_until: 0, health: [1.0; 3], launcher: 0, slim: Vec::new() }
}

#[cfg(feature = "tests-effects")]
/// One dogmaIM dispatch on the test client (Activate, Deactivate, ShipGetInfo).
pub(in crate::services) async fn dogma_call(client: &mut crate::client::Client, method: &str, args: &[marshal::Value]) -> infinity_service::call::CallResult {
    let kwargs = marshal::Value::Dict(vec![]);
    crate::services::dogma::dispatch(client, &infinity_service::call::Call { request: None, service: "dogmaIM", method, args, kwargs: &kwargs, bound: false, bind_params: None }).await
}

#[cfg(feature = "tests-effects")]
/// The item's `ShipGetInfo` instance fields.
pub(in crate::services::effects) async fn ship_info_item(client: &mut crate::client::Client, item: i64) -> marshal::Value {
    let marshal::Value::Dict(entries) = dogma_call(client, "ShipGetInfo", &[]).await.unwrap_or_else(|e| panic!("ShipGetInfo CallError: {e:?}")) else { panic!("ship info") };
    let Some((_, marshal::Value::Instance(_, fields))) = entries.iter().find(|(k, _)| k.as_int() == Some(item)) else { panic!("item info") };
    fields.as_ref().clone()
}

#[cfg(feature = "tests-effects")]
/// One fitted attribute of an item through the public `ShipGetInfo` path.
pub(in crate::services::effects) async fn fitted_attr(client: &mut crate::client::Client, item: i64, attr: i32) -> f64 {
    let fields = ship_info_item(client, item).await;
    let Some(marshal::Value::Dict(attrs)) = fields.get("attributes") else { panic!("attributes") };
    match attrs.iter().find(|(key, _)| key.as_int() == Some(i64::from(attr))) {
        Some((_, value)) => value.as_float().expect("attribute wire value"),
        None => client.sde.dogma.attribute(attr).and_then(|meta| meta.default_value).expect("attribute default"),
    }
}

#[cfg(feature = "tests-effects")]
/// Toggle a module online/offline through the real online path.
pub(in crate::services::effects) async fn module_online(client: &crate::client::Client, ship: i64, module: i64, on: bool) -> infinity_service::call::CallResult {
    crate::services::effects::online::set_online(&infinity_service::identity::Identity::from_session(&client.session), &client.db, &client.world, &client.sde,
        client.notify_tx.clone(), client.login.user_id, ship, module, on,
        |n| crate::services::effects::online::dispatch_notification(n, &client.world, &client.notify_tx, client.session.int("charid"))).await
}

#[cfg(any(feature = "tests-effects", feature = "tests-ships"))]
pub(in crate::services) const DURATION_MS: f64 = 1_500.0;

#[cfg(any(feature = "tests-effects", feature = "tests-ships"))]
pub(in crate::services) struct InSpace {
    pub fixture: crate::services::tests::fixture::ShipFixture,
    pub module: i64,
    pub client: crate::client::Client,
    pub rx: tokio::sync::mpsc::UnboundedReceiver<(String, Vec<marshal::Value>)>,
    pub system: i64,
}

#[cfg(any(feature = "tests-effects", feature = "tests-ships"))]
pub(in crate::services) async fn in_space(db: &crate::db::Db, sde: &std::sync::Arc<infinity_sde::Sde>, module_type: i32, effect: i32, attrs: &[(i32, f64)], extra: &[crate::services::tests::fixture::ShipItemSpec<'_>], initial_system: Option<i64>, world: Option<&std::sync::Arc<crate::space::World>>) -> InSpace {
    let _ = tracing_subscriber::fmt().with_env_filter("infinity_server=debug").with_test_writer().try_init();
    let system = match initial_system {
        None => sde.map.stations().find(|station| station.solar_system_id.is_some() && sde.map.celestial(station.station_id).is_some_and(|celestial| celestial.x.is_some() && celestial.y.is_some() && celestial.z.is_some())).and_then(|station| station.solar_system_id).expect("station with celestial"),
        Some(system) => {
            assert!(sde.map.celestials(system).any(|celestial| celestial.x.is_some() && celestial.y.is_some() && celestial.z.is_some()), "initial system celestials");
            system
        }
    };
    let data = sde.types.get(module_type).expect("fixture module type");
    let can_fit = |name: &dyn Fn(i32) -> String| (1..).map_while(|index| sde.dogma.attributes_by_name(&name(index)).next()).filter_map(|attribute| data.attribute(attribute.attribute_id)).map(|value| value as i32).filter(|value| *value > 0).collect::<Vec<_>>();
    let (groups, types) = (can_fit(&|index| format!("canFitShipGroup{index:02}")), can_fit(&|index| format!("canFitShipType{index}")));
    let hull = sde.types.iter().find(|ty| ty.published == Some(true) && ty.category_id == Some(infinity_core::consts::CATEGORY_SHIP) && ty.attribute(infinity_core::consts::dogma::ATTR_STRUCTURE_HP).is_some_and(|value| value > 0.0) && (groups.is_empty() && types.is_empty() || groups.contains(&ty.group_id.unwrap_or(0)) || types.contains(&ty.type_id))).map(|ty| ty.type_id).expect("published hull");
    let flag = crate::services::effects::fitting::rack(&sde.types, module_type).map(|(_, _, first)| first).expect("module rack");
    let duration = sde.dogma.effect(effect).and_then(|effect| effect.duration_attribute_id).expect("duration attribute");
    let mut attributes = vec![(duration, attrs.iter().find(|(id, _)| *id == duration).map(|(_, value)| *value).unwrap_or(DURATION_MS))];
    attributes.extend(attrs.iter().copied().filter(|(id, _)| *id != duration));
    let mut specs = vec![crate::services::tests::fixture::ShipItemSpec { type_id: module_type, flag_id: flag, quantity: 1, singleton: true, online: true, attributes: &attributes }];
    specs.extend_from_slice(extra);
    let fixture = crate::services::tests::fixture::create_ship(db, hull, crate::services::tests::fixture::ShipLocation::Docked { station: 1 }, &specs).await.unwrap();
    let mut outcome = None;
    let mut admitted = None;
    let result = crate::tests::catch_scenario(async {
        let x = crate::services::tests::fixture::space_arena_x(sde, system);
        db.execute("UPDATE game.items SET location_id=$2,x=$3,y=0,z=0 WHERE item_id=$1", &[&fixture.ship, &system, &x]).await.unwrap();
        db.execute("UPDATE game.characters SET ship_id=$2, solar_system_id=$3, station_id=NULL WHERE character_id=$1", &[&fixture.character, &fixture.ship, &system]).await.unwrap();
        for (attribute, value) in [(infinity_core::consts::dogma::ATTR_CAPACITOR_CAPACITY, 1e9), (infinity_core::consts::dogma::ATTR_RECHARGE_RATE, 1e6), (infinity_core::consts::dogma::ATTR_CPU_OUTPUT, 1e9), (infinity_core::consts::dogma::ATTR_POWER_OUTPUT, 1e9)] {
            infinity_storage::dao::items::dogma::set_override(db, fixture.ship, attribute, value).await.unwrap();
        }
        let (mut client, _peer) = match world {
            None => crate::services::tests::client(db.clone(), fixture.character).await,
            Some(shared) => {
                let cfg = std::sync::Arc::new(infinity_config::Config::default());
                let login = crate::handshake::Login { user_id: fixture.account, user_name: "test".into(), role: 0, client_id: 1, session_id: 1, language_id: "EN".into() };
                let (_listener, peer, client) = crate::services::tests::connected_client(db.clone(), sde.clone(), shared.clone(), cfg, login).await;
                (client, peer)
            }
        };
        if world.is_some() { client.session.apply(vec![("charid", marshal::Value::Int(fixture.character))]); }
        client.session.apply(vec![("userid", marshal::Value::Int(fixture.account)), ("role", marshal::Value::Int(0)), ("corpid", marshal::Value::Int(1)), ("shipid", marshal::Value::Int(fixture.ship)), ("solarsystemid", marshal::Value::Int(system)), ("solarsystemid2", marshal::Value::Int(system))]);
        client.login.user_id = fixture.account;
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        client.notify_tx = tx.clone();
        client.world.register_pilot(fixture.character, tx);
        admitted = Some(client.world.clone());
        client.world.set_online_session(fixture.character, infinity_core::session::OnlineSession::from_session(&client.session));
        let required = [module_type, hull].into_iter().chain(extra.iter().map(|spec| spec.type_id)).flat_map(|type_id| infinity_social::skills::requirements::requirements(sde, type_id)).fold(std::collections::BTreeMap::new(), |mut skills, (skill, level)| { skills.entry(skill).and_modify(|current: &mut i32| *current = (*current).max(level)).or_insert(level); skills });
        crate::services::skills::gm::apply(&mut client, fixture.character, infinity_social::skills::gm::Change::Set(required.into_iter().collect())).await.unwrap();
        admit(db, &client.world, system, ball(fixture.ship, hull, fixture.character, Some(fixture.character), x)).await;
        outcome = Some((client, rx, fixture.module()));
    }).await;
    let Ok(()) = result else {
        let panic = result.err().expect("caught setup panic");
        if let Err(error) = crate::services::tests::fixture::cleanup_ship(db, admitted.as_deref().or(world.map(std::convert::AsRef::as_ref)), fixture).await {
            panic!("{panic:?}; in-space fixture cleanup failed: {error}");
        }
        std::panic::resume_unwind(panic);
    };
    let (client, rx, module) = outcome.expect("setup result");
    InSpace { module, fixture, client, rx, system }
}

/// Establish a genuine owner-operated in-space refit facility through Drop
/// and its native deployment timer. Required authored policies and configured
/// exploration roots use the real host; unrelated optional dataset bundles
/// are excluded while authenticated retained content remains configured.
#[cfg(feature = "tests-effects")]
pub(in crate::services::effects) async fn refit_depot(space: &mut InSpace, sde: &std::sync::Arc<infinity_sde::Sde>, db: &crate::db::Db) {
    use crate::services::tests::fixture::{install_required_killmark_content, native_drop_item, park_clear_for_depot, start_content_host};
    static HOST: tokio::sync::OnceCell<()> = tokio::sync::OnceCell::const_new();
    HOST.get_or_init(|| async {
        let root = std::env::temp_dir().join(format!("refit-content-{}", crate::handshake::random_u64()));
        let source = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("lua");
        install_required_killmark_content(&root);
        std::fs::create_dir_all(root.join("content/fields_deployables/data")).expect("depot policy directory");
        for path in ["fields_deployables.lua", "content/fields_deployables/policy.lua", "content/fields_deployables/data/policy.json"] {
            std::fs::copy(source.join(path), root.join(path)).expect("authored depot content");
        }
        let mut config = infinity_config::Config::load(std::mem::size_of::<crate::dao::mining_ledger::progress::ProgressLog>()).expect("refit content configuration");
        config.lua.scripts_dir = root.to_string_lossy().into_owned();
        config.lua.content_data_dir = None;
        start_content_host(&config, db, sde, &space.client.world).await;
        std::fs::remove_dir_all(root).expect("remove refit script root");
    }).await;
    let (system, ship, owner) = (space.system, space.fixture.ship, space.fixture.character);
    let type_id = sde.types.iter().find(|ty| sde.space_components.depot(ty.type_id).is_some()).expect("published depot").type_id;
    let depot = item(db, type_id, owner, ship, infinity_core::consts::FLAG_CARGO, 1, true, false).await.unwrap();
    space.fixture.items.push(depot);
    park_clear_for_depot(&space.client.world, sde, system, ship).await;
    assert!(space.client.world.after(system, 1_100).await);
    assert_eq!(native_drop_item(&mut space.client, system, depot).await, depot);
    let ready = space.client.world.with(system, move |s| s.deployable(depot).expect("dropped depot").current.phase_ready_at).await.unwrap();
    let delay = infinity_core::time::unix_ms_from_filetime_ceil(ready).saturating_sub(infinity_core::time::now_ms()).max(0) as u64;
    assert!(space.client.world.after(system, delay + 200).await);
    space.client.world.with(system, move |s| {
        use crate::services::inventory::deployable_access::{self, DepotCapability};
        let (radius, position) = deployable_access::pilot_measure(s, ship, owner).expect("refitting pilot");
        let observed = deployable_access::sample(s, depot, position, radius).expect("deployed facility");
        assert!(deployable_access::admit(&observed, owner, DepotCapability::Refit, infinity_core::time::filetime_now()),
            "real depot must be active, owner-authorized and in fitting range: {observed:?}");
    }).await.unwrap();
}

#[cfg(any(feature = "tests-effects", feature = "tests-ships"))]
pub(in crate::services) async fn teardown(db: &crate::db::Db, space: InSpace) {
    let InSpace { fixture, module, client, system, .. } = space;
    crate::services::combat::reset(&client);
    let _ = client.world.after(system, 200).await;
    {
        let mut state = crate::services::combat::state();
        state.active_cycles.remove(&module);
        state.cycle_deadlines.retain(|&(_, other)| other != module);
        if let Some(active) = state.active.remove(&module) { active.stop.store(true, std::sync::atomic::Ordering::Relaxed); }
        state.activation_generation.remove(&module);
    }
    for depot in infinity_storage::dao::items::space_items::by_items(db, &fixture.items).await.unwrap() {
        client.world.remove_ball(system, depot.item_id).await;
        for job in [
            crate::services::ship::deployables::jobs::lifecycle_id(depot.deployment_id, 0),
            crate::services::ship::deployables::jobs::expiry_id(depot.deployment_id, depot.expires_at),
        ] {
            infinity_storage::dao::jobs::cancel(db, &job).await.unwrap();
        }
        db.execute("DELETE FROM game.space_item_state WHERE item_id=$1", &[&depot.item_id]).await.unwrap();
    }
    crate::services::tests::fixture::cleanup_ship(db, Some(&*client.world), fixture).await.unwrap();
}

#[cfg(any(feature = "tests-effects", feature = "tests-ships"))]
pub(in crate::services) fn effect_name(sde: &infinity_sde::Sde, effect: i32) -> String {
    sde.dogma.effect(effect).and_then(|effect| effect.name.clone()).expect("effect name")
}

#[cfg(feature = "tests-effects")]
pub(in crate::services::effects) fn activate_args(space: &InSpace, name: &str) -> Vec<marshal::Value> {
    vec![marshal::Value::Int(space.module), marshal::Value::str(name), marshal::Value::None, marshal::Value::Int(100)]
}

#[cfg(feature = "tests-effects")]
pub(in crate::services::effects) fn module_fx_count(events: &[marshal::Value], module: i64, start: i64) -> usize {
    let mut count = 0;
    for event in events {
        let marshal::Value::Tuple(envelope) = event else { continue };
        let Some(marshal::Value::Tuple(call)) = envelope.get(1) else { continue };
        if call.first() != Some(&marshal::Value::str("OnSpecialFX")) { continue; }
        let Some(marshal::Value::Tuple(args)) = call.get(1) else { continue };
        if args.get(1) == Some(&marshal::Value::Int(module)) && args.get(7).and_then(marshal::Value::as_int) == Some(start) { count += 1; }
    }
    count
}

#[cfg(feature = "tests-effects")]
pub(in crate::services::effects) fn fx_count(events: &mut tokio::sync::mpsc::UnboundedReceiver<crate::space::SceneDelivery>, module: i64, start: i64) -> usize {
    let mut count = 0;
    while let Ok(delivery) = events.try_recv() {
        if matches!(&delivery, crate::space::SceneDelivery::Notify { event: "OnFleetStateChange", .. }) { continue; }
        count += module_fx_count(&crate::space::system::tests::events::destiny(delivery), module, start);
    }
    count
}

#[cfg(feature = "tests-effects")]
/// Hold the character row across `work`, then release it. The work must finish
/// its actor turn and capture its receipt before this function returns.
pub(in crate::services::effects) async fn fenced<T>(character: i64, work: impl std::future::Future<Output = T>) -> T {
    let cfg = crate::tests::database::test_database();
    let (mut client, connection) = cfg.to_pg_config().unwrap().connect(tokio_postgres::NoTls).await.unwrap();
    let connection = tokio::spawn(async move { connection.await.unwrap(); });
    let hold = client.transaction().await.unwrap();
    hold.query_one("SELECT character_id FROM game.characters WHERE character_id = $1 FOR UPDATE", &[&character]).await.unwrap();
    let value = work.await;
    hold.rollback().await.unwrap();
    connection.abort();
    value
}

#[cfg(feature = "tests-effects")]
/// Wait for the held receipt's one disposition, then read its canonical row.
pub(in crate::services::effects) async fn committed_row(db: &crate::db::Db, receipt: crate::services::crimewatch::law::CrimeAttempt) -> crate::progress::EventEnvelope {
    let key = receipt.key().to_owned();
    let event = receipt.event().clone();
    let source = receipt.source();
    let disposition = tokio::time::timeout(std::time::Duration::from_secs(15), async {
        loop {
            if let Some(disposition) = receipt.disposition() { break disposition; }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    }).await.expect("the same receipt reaches one disposition");
    assert_eq!(disposition, crate::services::crimewatch::law::CrimeDisposition::Committed);
    let stored = crate::dao::progress::source(db, "business", &key).await.unwrap().expect("the committed receipt has its canonical row");
    assert_eq!(stored.source_key, key);
    assert_eq!(stored.event, event);
    assert_eq!(crate::lua::events::combat::subject(&stored.event), source.actual_actor_character);
    stored
}

#[cfg(feature = "tests-effects")]
pub(in crate::services::effects) async fn cleanup_business_rows(db: &crate::db::Db, f: crate::services::combat::tests::remote_repair_db::Fixture) {
    db.transaction(|tx, _: &mut ()| Box::pin(async move {
        crate::services::tests::fixture::cleanup_progress(tx, &[f.account, f.source, f.target], &[f.source, f.target]).await
    }), |(), ()| async { Ok(()) }).await.unwrap();
    db.execute("DELETE FROM game.kill_rights WHERE from_id = $1 OR to_id = $1 OR from_id = $2 OR to_id = $2", &[&f.source, &f.target]).await.unwrap();
}
