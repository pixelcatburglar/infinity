use super::fixture::{self, Carrier};
use std::time::Duration;

#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL and published fighter content"]
async fn lua_ability_slots_pay_on_native_start_and_retire_by_rpc_or_control() {
    use marshal::Value;
    use crate::services::effects::projection::ProjectionSource;
    use infinity_core::consts::dogma::{EFFECT_EXCLUDED_6440, EFFECT_EXCLUDED_6441};
    if fixture::run_isolated(concat!(module_path!(), "::lua_ability_slots_pay_on_native_start_and_retire_by_rpc_or_control")) { return; }
    for rebind in [false, true] {
        let carrier = Carrier::create().await;
        let world = carrier.world(&infinity_config::scheduler::SchedulerConfig::default());
        let login = crate::handshake::Login { user_id: carrier.account, user_name: "fighter".into(), role: 0, client_id: 1, session_id: 1, language_id: "EN".into() };
        let (_listener, _peer, mut client) = crate::services::tests::connected_client(carrier.db.clone(), carrier.sde.clone(), world.clone(), std::sync::Arc::new(infinity_config::Config::default()), login).await;
        let (sender, mut notices) = tokio::sync::mpsc::unbounded_channel();
        client.notify_tx = sender.clone();
        let _pilot = fixture::bind_launch_pilot(&world, &carrier, sender).await;
        client.session.apply(vec![
            ("charid", Value::Int(carrier.owner)), ("shipid", Value::Int(carrier.ship)),
            ("solarsystemid", Value::Int(carrier.system)), ("solarsystemid2", Value::Int(carrier.system)), ("stationid", Value::None),
        ]);
        let outcome = crate::tests::catch_scenario(async {
            let squadron = fixture::launch_in_space(&carrier, &world, 159).await;
            let pin = carrier.policy();
            let spec = pin.fighters().unwrap().carrier.iter().find(|spec| spec.type_id == carrier.fighter_type).unwrap();
            let slot = i64::from(spec.slots.iter().find(|slot| matches!(slot.effect_id, EFFECT_EXCLUDED_6440 | EFFECT_EXCLUDED_6441)).expect("real fighter propulsion slot").slot);
            let index = usize::try_from(slot).unwrap();
            let resources = move |system: &mut crate::space::System| system.installed_squadron(squadron).unwrap().0.members().iter().map(|member| member.slots).collect::<Vec<_>>();
            let before = world.with(carrier.system, resources).await.unwrap();
            let empty = Value::Dict(vec![]);
            let malformed = [Value::List(vec![Value::Int(squadron)]), Value::Int(3)];
            let call = infinity_service::call::Call { request: None, service: "fighterMgr", method: "CmdActivateAbilitySlots", args: &malformed, kwargs: &empty, bound: false, bind_params: None };
            assert!(crate::lua::dispatch(&mut client, &call).await.unwrap().is_err());
            assert_eq!(world.with(carrier.system, resources).await.unwrap(), before);
            let args = [Value::List(vec![Value::Int(squadron), Value::Int(squadron), Value::Int(carrier.ship)]), Value::Int(slot)];
            let call = infinity_service::call::Call { args: &args, ..call };
            let result = crate::lua::dispatch(&mut client, &call).await.unwrap().unwrap();
            let Value::Dict(entries) = result else { panic!("missing per-fighter activation results") };
            assert!(entries.iter().any(|(key, value)| *key == Value::Int(squadron) && *value == Value::None));
            assert!(entries.iter().any(|(key, value)| *key == Value::Int(carrier.ship) && *value != Value::None));
            tokio::time::timeout(Duration::from_secs(10), async {
                loop {
                    let (name, args) = notices.recv().await.unwrap();
                    if name == "OnFighterAbilitySlotActivated" && args[0] == Value::Int(squadron) && args[1] == Value::Int(slot) { break; }
                }
            }).await.expect("no successful native fighter effect");
            let paid = world.with(carrier.system, resources).await.unwrap();
            for (previous, current) in before.iter().zip(&paid) {
                assert_eq!(current[index].unwrap().remaining, previous[index].unwrap().remaining.map(|remaining| remaining - 1));
                for other in 0..3 {
                    if other != index { assert_eq!(current[other], previous[other]); }
                }
            }
            let owner = carrier.owner;
            let parent = carrier.ship;
            let source = ProjectionSource::Fighter { squadron, slot: u8::try_from(slot).unwrap() };
            world.with(carrier.system, move |system| {
                assert!(system.projections_on(squadron).iter().any(|projection| projection.source == source));
                let replay = system.fighter_active_replay(owner, parent).expect("valid retained member resources");
                assert!(replay.iter().any(|args| args[0] == Value::Int(squadron) && args[1] == Value::Int(slot)));
                let contact = crate::space::fighters::movement::claim_landing(system, owner, parent, squadron).unwrap();
                assert!(!system.bind_control(squadron, Some(parent), Some(owner)));
                assert!(contact.release(system).is_some());
                assert_eq!(system.fighter_active_replay(owner, parent).unwrap(), replay);
                if rebind {
                    assert!(system.bind_control(squadron, Some(parent), Some(owner)));
                }
            }).await.unwrap();
            let stop_args = [Value::List(vec![Value::Int(squadron)]), Value::Int(slot)];
            let stop = infinity_service::call::Call { request: None, service: "fighterMgr", method: "CmdDeactivateAbilitySlots", args: &stop_args, kwargs: &empty, bound: false, bind_params: None };
            assert_eq!(crate::lua::dispatch(&mut client, &stop).await.unwrap().unwrap(), Value::Dict(vec![(Value::Int(squadron), Value::None)]));
            tokio::time::timeout(Duration::from_secs(10), async {
                loop {
                    let (name, args) = notices.recv().await.unwrap();
                    if name == "OnFighterAbilitySlotDeactivated" && args[0] == Value::Int(squadron) && args[1] == Value::Int(slot) { break; }
                }
            }).await.expect("native slot retirement was not delivered");
            assert_eq!(world.with(carrier.system, resources).await.unwrap(), paid);
            assert!(world.with(carrier.system, move |system|
                !system.projections_on(squadron).iter().any(|projection| projection.source == source)
                && !system.fighter_active_replay(owner, parent).expect("valid retained member resources").iter().any(|args| args[0] == Value::Int(squadron) && args[1] == Value::Int(slot))
            ).await.unwrap());
        }).await;
        world.fighters_close_public();
        world.fighters_drain().await;
        fixture::cleanup(&carrier).await;
        if let Err(panic) = outcome { std::panic::resume_unwind(panic); }
    }
}
