use super::fixture::{self, Carrier};
use std::time::Duration;
use infinity_core::consts::dogma::{ATTR_STRUCTURE_HP, ATTR_SHIELD_CAPACITY, ATTR_SIGNATURE_RADIUS, ATTR_ENTITY_ARMOR_REPAIR_AMOUNT, EFFECT_EXCLUDED_6554};
use crate::space::fighters::abilities::Target;
use marshal::Value;

#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL and published fighter content"]
async fn committed_terminal_outlives_caller_and_cannot_replay() {
    if fixture::run_isolated(concat!(module_path!(), "::committed_terminal_outlives_caller_and_cannot_replay")) { return; }
    let carrier = Carrier::for_effect(EFFECT_EXCLUDED_6554).await;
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
        let slot = u8::try_from(spec.slots.iter().find(|slot| slot.effect_id == EFFECT_EXCLUDED_6554).unwrap().slot).unwrap();
        // Use an actual shieldless, non-repairing NPC so its wounded condition
        // cannot repair or passively recharge while the source transaction waits.
        let npc_type = carrier.sde.types.iter().find(|kind| kind.category_id == Some(11)
            && carrier.sde.types.attribute(kind.type_id, ATTR_STRUCTURE_HP).is_some_and(|hp| hp > 1.0)
            && carrier.sde.types.attribute(kind.type_id, ATTR_SIGNATURE_RADIUS).is_some_and(|signature| signature > 0.0)
            && carrier.sde.types.attribute(kind.type_id, ATTR_SHIELD_CAPACITY).unwrap_or(0.0) <= 0.0
            && carrier.sde.types.attribute(kind.type_id, ATTR_ENTITY_ARMOR_REPAIR_AMOUNT).unwrap_or(0.0) <= 0.0
            && !carrier.sde.types.effects(kind.type_id).iter().any(|effect| effect.effect_id == 6884)
        ).expect("published non-repairing shieldless NPC").type_id;
        let position = world.with(carrier.system, move |system| system.sample_position(squadron).unwrap()).await.unwrap();
        let target = crate::services::combat::npc::spawn(&carrier.db, &world, carrier.system,
            carrier.sde.types.get(npc_type).unwrap(), 1, position, infinity_core::time::now_ms(), None).await.unwrap();
        let empty = Value::Dict(vec![]);
        let args = [Value::Int(target)];
        let call = infinity_service::call::Call { request: None, service: "dogmaIM", method: "AddTarget", args: &args, kwargs: &empty, bound: true, bind_params: None };
        crate::services::dispatch(&mut client, &call).await.unwrap();
        let owner = carrier.owner;
        tokio::time::timeout(Duration::from_secs(30), async {
            while !crate::services::combat::targeting_charges::targets_of(owner).contains(&target) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }).await.expect("native target lock");
        let before = world.with(carrier.system, move |system| {
            let max_hull = system.combat_health_scalars(target).expect("native NPC health").0[2];
            assert!(max_hull.is_finite() && max_hull > 1.0, "native NPC needs more than one hull HP");
            system.set_condition_fraction_mask(target, 0b011, 0.0);
            system.set_condition_fraction_mask(target, 0b100, 1.0 / max_hull);
            let snapshot = system.combat_condition_snapshot(target).expect("native NPC condition");
            let condition = snapshot.single().expect("ordinary NPC");
            assert_eq!(&condition.now[..2], &[0.0, 0.0]);
            assert!((condition.now[2] - 1.0).abs() < 1e-6, "native NPC retains one hull HP");
            condition.now
        }).await.unwrap();
        let identity = carrier.identity();
        let order = world.with(carrier.system, move |system| {
            let fence = system.activate_fighter(identity, squadron, slot, Target::Item(target)).unwrap();
            system.fighter_order(fence).unwrap()
        }).await.unwrap();
        let gate = infinity_economy::market::lock().await;
        let db = carrier.db.clone();
        let actor_world = world.clone();
        let system_id = carrier.system;
        let mut caller = tokio::spawn(async move { super::super::kamikaze::attack(&db, &actor_world, system_id, order).await });
        tokio::select! {
            result = &mut caller => {
                let controller = carrier.ship;
                let law = world.with(carrier.system, move |system| [squadron, controller, target].map(|id| {
                    let membership = system.combat_membership_generation(id);
                    (id, membership, membership.is_some_and(|membership| system.has_current_law(id, membership)))
                })).await;
                panic!("terminal caller completed before owned source cohort stage: result={result:?}, source/controller/target law={law:?}");
            }
            staged = tokio::time::timeout(Duration::from_secs(10), async {
                while !world.with(carrier.system, move |system| system.installed_squadron(squadron).is_some_and(|(squadron, _, _)| squadron.live() == 0)).await.unwrap() {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            }) => {
                assert!(staged.is_ok(), "owned source cohort stage timed out: caller pending");
            }
        }
        assert_eq!(world.with(carrier.system, move |system| system.combat_condition_snapshot(target).expect("native NPC condition").single().expect("ordinary NPC").now).await.unwrap(), before, "no blast before source commit");
        caller.abort();
        assert!(caller.await.unwrap_err().is_cancelled());
        drop(gate);
        tokio::time::timeout(Duration::from_secs(10), async {
            while world.with(carrier.system, move |system| system.contains(squadron) || system.contains(target)).await.unwrap() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }).await.expect("owned source commit and native lethal target receipt");
        let row = carrier.db.query_one("SELECT COALESCE(sum(quantity),0)::bigint AS quantity FROM game.items WHERE item_id=$1", &[&squadron]).await.unwrap();
        assert_eq!(row.get::<_, i64>("quantity"), 0);
        let mut terminal = Vec::new();
        while let Ok((name, args)) = notices.try_recv() {
            if args.first() == Some(&Value::Int(squadron)) && matches!(name.as_str(), "OnFighterAbilitySlotActivated" | "OnFighterAbilitySlotDeactivated") { terminal.push((name, args)); }
        }
        let activated: Vec<_> = terminal.iter().filter(|(name, _)| name == "OnFighterAbilitySlotActivated").collect();
        assert_eq!(activated.len(), 1);
        assert_eq!(activated[0].1[1], Value::Int(i64::from(slot)));
        assert_eq!(activated[0].1[2], Value::None, "cohort fee does not fabricate finite charges");
        assert_eq!(activated[0].1[5], Value::None, "cohort fee does not fabricate a cooldown");
        assert_eq!(terminal.iter().filter(|(name, _)| name == "OnFighterAbilitySlotDeactivated").count(), 1);
        assert!(!world.with(carrier.system, move |system| system.deactivate_fighter(identity, squadron, slot)).await.unwrap());
    }).await;
    world.fighters_close_public();
    world.fighters_drain().await;
    fixture::cleanup(&carrier).await;
    if let Err(panic) = outcome { std::panic::resume_unwind(panic); }
}
