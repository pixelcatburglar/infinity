//! Shared real-carrier setup, public RPC, target and resource observations.
//! No synthetic content or direct family-function invocation is used here.
use std::{sync::Arc, time::Duration};
use infinity_core::consts::dogma::*;
use marshal::Value;
use crate::{client::Client, space::{System, World}}; use infinity_service::call::{Call, CallResult};
use infinity_core::vector::V3;
use super::super::fixture::{self as carrier_fixture, Carrier};
use crate::space::fighters::resources::MemberSlots;

pub(super) struct Pilot {
    pub client: Client,
    pub notices: tokio::sync::mpsc::UnboundedReceiver<(String, Vec<Value>)>,
    _listener: tokio::net::TcpListener,
    _peer: tokio::net::TcpStream,
    _binding: Arc<crate::space::containment::PilotBinding>,
}

impl Pilot {
    async fn new(carrier: &Carrier, world: &Arc<World>) -> Self {
        // Persisted overrides are installed by the ordinary piloted-ball loader.
        for (attribute, value) in [(ATTR_SCAN_RESOLUTION, 1e9), (ATTR_MAX_TARGET_RANGE, 1e9), (ATTR_MAX_LOCKED_TARGETS, 10.0)] {
            assert!(infinity_storage::dao::items::dogma::set_override(&carrier.db, carrier.ship, attribute, value).await.unwrap());
        }
        let login = crate::handshake::Login { user_id: carrier.account, user_name: "fighter".into(), role: 0,
            client_id: carrier.account, session_id: 1, language_id: "EN".into() };
        let (listener, peer, mut client) = crate::services::tests::connected_client(carrier.db.clone(), carrier.sde.clone(), world.clone(),
            Arc::new(infinity_config::Config::default()), login).await;
        let (sender, notices) = tokio::sync::mpsc::unbounded_channel();
        client.notify_tx = sender.clone();
        let binding = carrier_fixture::bind_launch_pilot(world, carrier, sender).await;
        client.session.apply(vec![("charid", Value::Int(carrier.owner)), ("shipid", Value::Int(carrier.ship)),
            ("corpid", Value::Int(1)), ("solarsystemid", Value::Int(carrier.system)),
            ("solarsystemid2", Value::Int(carrier.system)), ("stationid", Value::None)]);
        let mut pilot = Self { client, notices, _listener: listener, _peer: peer, _binding: binding };
        pilot.rpc("crimewatch", "SetSafetyLevel", &[Value::Int(2)]).await.unwrap();
        assert!(crate::services::crimewatch::safety::current(carrier.owner).is_ok());
        pilot
    }

    pub(super) async fn rpc(&mut self, service: &str, method: &str, args: &[Value]) -> CallResult {
        let kwargs = Value::Dict(vec![]);
        let call = Call { request: None, service, method, args, kwargs: &kwargs, bound: service != "fighterMgr", bind_params: None };
        if service == "fighterMgr" { crate::lua::dispatch(&mut self.client, &call).await.expect("real fighter Lua claim") }
        else { crate::services::dispatch(&mut self.client, &call).await }
    }

    pub(super) async fn lock(&mut self, target: i64) {
        self.rpc("dogmaIM", "AddTarget", &[Value::Int(target)]).await.unwrap();
        let owner = self.client.session.int("charid").unwrap();
        tokio::time::timeout(Duration::from_secs(10), async {
            while !crate::services::combat::targeting_charges::has_target(owner, target) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }).await.expect("public native target acquisition");
    }

    pub(super) async fn notice(&mut self, name: &str, squadron: i64, slot: u8) -> Vec<Value> {
        tokio::time::timeout(Duration::from_secs(120), async {
            loop {
                let (event, args) = self.notices.recv().await.expect("pilot notice channel");
                if event == name && args.first() == Some(&Value::Int(squadron)) && args.get(1) == Some(&Value::Int(i64::from(slot))) {
                    return args;
                }
            }
        }).await.unwrap_or_else(|_| panic!("missing {name} for {squadron}/{slot}"))
    }
}

pub(super) struct Rig {
    pub carrier: Carrier,
    pub world: Arc<World>,
    pub pilot: Pilot,
    pub squadron: i64,
    pub slot: u8,
    pub target: Option<(Carrier, Pilot)>,
    before: Vec<MemberSlots>,
}

impl Rig {
    pub(super) async fn new(effect: i32, targeted: bool) -> Self {
        let _ = tracing_subscriber::fmt().with_max_level(tracing::Level::WARN).with_test_writer().try_init();
        let carrier = Carrier::for_effect(effect).await;
        let world = carrier.world(&infinity_config::scheduler::SchedulerConfig::default());
        let pilot = Pilot::new(&carrier, &world).await;
        let squadron = carrier_fixture::launch_in_space(&carrier, &world, 159).await;
        let pin = carrier.policy();
        let slot = pin.fighters().unwrap().carrier.iter().find(|kind| kind.type_id == carrier.fighter_type).unwrap()
            .slots.iter().find(|slot| slot.effect_id == effect).unwrap().slot.try_into().unwrap();
        let before = resources(&world, carrier.system, squadron).await;
        let target = if targeted {
            let target = if matches!(effect, EFFECT_EXCLUDED_6464 | EFFECT_EXCLUDED_6436) {
                Carrier::for_warp_target(effect).await
            } else { Carrier::for_effect(effect).await };
            assert_eq!(target.system, carrier.system, "same published non-empire fixture location");
            // A real nonlethal target: no passive shield recharge obscures damage;
            // slow capacitor recharge makes the native neutralizer debit observable.
            for (attribute, value) in [(ATTR_SHIELD_CAPACITY, 0.0), (ATTR_ARMOR_HP, 1e9),
                (ATTR_STRUCTURE_HP, 1e9), (ATTR_SIGNATURE_RADIUS, 1e9),
                (ATTR_CAPACITOR_CAPACITY, 1e6), (ATTR_RECHARGE_RATE, 1e12)] {
                assert!(infinity_storage::dao::items::dogma::set_override(&target.db, target.ship, attribute, value).await.unwrap());
            }
            if effect == EFFECT_EXCLUDED_6437 {
                let strengths = world.with(carrier.system, move |s| s.with_combat_fit(squadron, |fit, key, _|
                    infinity_sde::dogma::python_effects::fighters::ECM_STRENGTH.map(|attr| fit.dogma.value(key, attr))).unwrap()).await.unwrap();
                let (primary, strength) = strengths.into_iter().enumerate().max_by(|a, b| a.1.total_cmp(&b.1)).unwrap();
                assert!(strength > 0.0 && before.len() > 1);
                let sensors = [ATTR_SCAN_GRAVIMETRIC_STRENGTH, ATTR_SCAN_LADAR_STRENGTH, ATTR_SCAN_MAGNETOMETRIC_STRENGTH, ATTR_SCAN_RADAR_STRENGTH];
                for (index, attribute) in sensors.into_iter().enumerate() {
                    let defense = if index == primary { strength * (before.len() as f64 - 0.5) } else { 0.0 };
                    assert!(infinity_storage::dao::items::dogma::set_override(&target.db, target.ship, attribute, defense).await.unwrap());
                }
            }
            let target_pilot = Pilot::new(&target, &world).await;
            Some((target, target_pilot))
        } else { None };
        let mut rig = Self { carrier, world, pilot, squadron, slot, target, before };
        if let Some((target, _)) = &rig.target { let id = target.ship; rig.pilot.lock(id).await; }
        rig
    }

    pub(super) fn target_id(&self) -> i64 { self.target.as_ref().unwrap().0.ship }

    pub(super) async fn activate(&mut self, target: Option<Value>) {
        let mut args = vec![Value::List(vec![Value::Int(self.squadron)]), Value::Int(i64::from(self.slot))];
        args.extend(target);
        assert_eq!(self.pilot.rpc("fighterMgr", "CmdActivateAbilitySlots", &args).await.unwrap(),
            Value::Dict(vec![(Value::Int(self.squadron), Value::None)]));
        self.pilot.notice("OnFighterAbilitySlotActivated", self.squadron, self.slot).await;
    }

    pub(super) async fn stop(&mut self) {
        let args = [Value::List(vec![Value::Int(self.squadron)]), Value::Int(i64::from(self.slot))];
        assert_eq!(self.pilot.rpc("fighterMgr", "CmdDeactivateAbilitySlots", &args).await.unwrap(),
            Value::Dict(vec![(Value::Int(self.squadron), Value::None)]));
    }

    pub(super) async fn attrs<const N: usize>(&self, item: i64, attributes: [i32; N]) -> [f64; N] {
        self.world.with(self.carrier.system, move |s| s.with_combat_fit(item, |fit, key, _|
            attributes.map(|attribute| fit.dogma.value(key, attribute))).unwrap()).await.unwrap()
    }

    pub(super) async fn point(&self, distance: f64) -> V3 {
        let squadron = self.squadron;
        self.world.with(self.carrier.system, move |s| crate::space::add(s.sample_position(squadron).unwrap(),
            crate::space::scale(s.heading(squadron).unwrap(), distance))).await.unwrap()
    }

    pub(super) async fn place_target(&self, position: V3) {
        let target = self.target_id();
        self.world.with(self.carrier.system, move |s| s.set_ball_position(target, position, |_, _| true)).await.unwrap();
        self.settle().await;
    }

    pub(super) async fn settle(&self) { assert!(self.world.after(self.carrier.system, 1_100).await); }

    pub(super) async fn wait(&self, predicate: impl Fn(&mut System) -> bool + Send + Sync + 'static) {
        let predicate = Arc::new(predicate);
        tokio::time::timeout(Duration::from_secs(120), async {
            loop {
                let predicate = predicate.clone();
                if self.world.with(self.carrier.system, move |s| predicate(s)).await.unwrap() { break; }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }).await.expect("native fighter family result");
    }

    pub(super) async fn assert_paid_once(&self) -> Vec<MemberSlots> {
        let paid = resources(&self.world, self.carrier.system, self.squadron).await;
        assert_eq!(paid.len(), self.before.len(), "no member creation or loss");
        for (before, after) in self.before.iter().zip(&paid) {
            for index in 0..3 {
                if index == usize::from(self.slot) {
                    assert_eq!(after[index].unwrap().remaining, before[index].unwrap().remaining.map(|count| count - 1));
                } else { assert_eq!(after[index], before[index]); }
            }
        }
        paid
    }

    pub(super) async fn assert_resources(&self, paid: Vec<MemberSlots>) {
        assert_eq!(resources(&self.world, self.carrier.system, self.squadron).await, paid, "stopping/expiry does not refund or spend again");
    }

    pub(super) async fn finish(self) {
        self.world.fighters_close_public();
        self.world.fighters_drain().await;
        crate::services::combat::reset_pilot(&self.world, self.carrier.owner, Some((self.carrier.system, self.carrier.ship)));
        if let Some((target, _)) = &self.target {
            crate::services::combat::reset_pilot(&self.world, target.owner, Some((target.system, target.ship)));
        }
        self.world.remove_ball(self.carrier.system, self.squadron).await;
        self.world.remove_ball(self.carrier.system, self.carrier.ship).await;
        if let Some((target, _)) = &self.target { self.world.remove_ball(target.system, target.ship).await; }
        if let Some((target, _)) = &self.target { carrier_fixture::cleanup(target).await; }
        carrier_fixture::cleanup(&self.carrier).await;
    }
}

async fn resources(world: &World, system: i64, source: i64) -> Vec<MemberSlots> {
    world.with(system, move |s| s.installed_squadron(source).unwrap().0.members().iter().map(|member| member.slots).collect()).await.unwrap()
}

pub(super) fn point_value(point: V3) -> Value { Value::Tuple(point.into_iter().map(Value::Float).collect()) }

pub(super) fn close(actual: f64, expected: f64) {
    assert!((actual - expected).abs() <= expected.abs().max(1.0) * 1e-6, "{actual} != {expected}");
}
