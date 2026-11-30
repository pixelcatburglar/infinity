use super::fixture::{self, Carrier};
use infinity_core::consts::dogma::EFFECT_EXCLUDED_6485;
use crate::space::fighters::abilities::Target;

#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL and published fighter content"]
async fn native_bomb_refuses_unaligned_start_then_pays_only_the_inserted_flight() {
    if fixture::run_isolated(concat!(module_path!(), "::native_bomb_refuses_unaligned_start_then_pays_only_the_inserted_flight")) { return; }
    let carrier = Carrier::for_effect(EFFECT_EXCLUDED_6485).await;
    let world = carrier.world(&infinity_config::scheduler::SchedulerConfig::default());
    let (sender, _notices) = tokio::sync::mpsc::unbounded_channel();
    let _pilot = fixture::bind_launch_pilot(&world, &carrier, sender).await;
    let outcome = crate::tests::catch_scenario(async {
        let squadron = fixture::launch_in_space(&carrier, &world, 159).await;
        let pin = carrier.policy();
        let spec = pin.fighters().unwrap().carrier.iter().find(|spec| spec.type_id == carrier.fighter_type).unwrap();
        let slot = u8::try_from(spec.slots.iter().find(|slot| slot.effect_id == EFFECT_EXCLUDED_6485).unwrap().slot).unwrap();
        let identity = carrier.identity();
        let resources = move |system: &mut crate::space::System| system.installed_squadron(squadron).unwrap().0.members().iter().map(|member| member.slots).collect::<Vec<_>>();
        let before = world.with(carrier.system, resources).await.unwrap();
        let order = world.with(carrier.system, move |system| {
            let point = crate::space::add(system.sample_position(squadron).unwrap(), crate::space::scale(system.heading(squadron).unwrap(), -10_000.0));
            let fence = system.activate_fighter(identity, squadron, slot, Target::Point(point)).unwrap();
            system.fighter_order(fence).unwrap()
        }).await.unwrap();
        assert!(!super::super::bomb::launch(&carrier.db, &world, carrier.system, order).await.unwrap());
        assert_eq!(world.with(carrier.system, resources).await.unwrap(), before);
        let order = world.with(carrier.system, move |system| {
            assert!(system.deactivate_fighter(identity, squadron, slot));
            assert!(!system.balls().any(|ball| ball.slim.iter().any(|(key, value)| *key == "sourceShipID" && value.as_int() == Some(squadron))));
            let point = crate::space::add(system.sample_position(squadron).unwrap(), crate::space::scale(system.heading(squadron).unwrap(), 10_000.0));
            let fence = system.activate_fighter(identity, squadron, slot, Target::Point(point)).unwrap();
            system.fighter_order(fence).unwrap()
        }).await.unwrap();
        assert!(super::super::bomb::launch(&carrier.db, &world, carrier.system, order).await.unwrap());
        let paid = world.with(carrier.system, resources).await.unwrap();
        for (old, current) in before.iter().zip(&paid) {
            assert_eq!(current[usize::from(slot)].unwrap().remaining, old[usize::from(slot)].unwrap().remaining.map(|remaining| remaining - 1));
        }
        world.with(carrier.system, move |system| {
            let flights: Vec<_> = system.balls().filter(|ball| ball.slim.iter().any(|(key, value)| *key == "sourceShipID" && value.as_int() == Some(squadron))).map(|ball| ball.id).collect();
            assert_eq!(flights.len(), 1);
            assert!(system.deactivate_fighter(identity, squadron, slot));
            assert!(system.contains(flights[0]), "stopping future shots does not refund or cancel an accepted bomb");
            system.remove_ball(flights[0]);
        }).await.unwrap();
        assert_eq!(world.with(carrier.system, resources).await.unwrap(), paid);
    }).await;
    world.fighters_close_public();
    world.fighters_drain().await;
    fixture::cleanup(&carrier).await;
    if let Err(panic) = outcome { std::panic::resume_unwind(panic); }
}
