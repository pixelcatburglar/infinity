//! Real producer, deadline, capacity retry and stale-completion ownership.
use super::fixture::{self, Carrier};
use super::fixture::wait_until;
use infinity_storage::dao::fighters;
use infinity_storage::dao::items::loading::ItemQuery;
use crate::services::fighters::{self as tubes, lifecycle::{self, OwnedTask}};
use crate::space::fighters::tubes::{READY, UNLOADING};
use infinity_core::consts::FLAG_FIGHTER_BAY;

#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL pointing to a dedicated database"]
async fn producer_deadline_capacity_backoff_and_successor() {
    if fixture::run_isolated(concat!(module_path!(), "::producer_deadline_capacity_backoff_and_successor")) { return; }
    let carrier = Carrier::create().await;
    let foreign = crate::services::tests::fixture::create(&carrier.db).await.unwrap();
    let mut settings = infinity_config::scheduler::SchedulerConfig::default();
    settings.poll_secs = 1;
    settings.retry_base_secs = 1;
    let world = carrier.world(&settings);
    let (notices, mut received) = tokio::sync::mpsc::unbounded_channel();
    world.register_pilot(carrier.owner, notices);
    let (stop, shutdown) = tokio::sync::watch::channel(false);
    let mut runner = None;
    let outcome = crate::tests::catch_scenario(async {
        let flag = 159;
        let source = carrier.source();
        let (skill, level) = infinity_social::skills::requirements::requirements(&carrier.sde, carrier.fighter_type).find(|(_, level)| *level > 0).unwrap();
        carrier.set_skill(skill, 0).await;
        assert!(tubes::load(&carrier.identity(), &carrier.db, &world, &carrier.sde, source, flag, carrier.policy()).await.is_err());
        carrier.assert_untouched(carrier.owner).await;
        carrier.set_skill(skill, level).await;
        carrier.db.execute("UPDATE game.items SET owner_id=$2 WHERE item_id=$1", &[&source, &foreign.character]).await.unwrap();
        assert!(tubes::load(&carrier.identity(), &carrier.db, &world, &carrier.sde, source, flag, carrier.policy()).await.is_err());
        carrier.assert_untouched(foreign.character).await;
        assert!(received.try_recv().is_err());
        carrier.db.execute("UPDATE game.items SET owner_id=$2 WHERE item_id=$1", &[&source, &carrier.owner]).await.unwrap();
        let bound = tubes::load(&carrier.identity(), &carrier.db, &world, &carrier.sde, source, flag, carrier.policy()).await.unwrap();
        carrier.record(bound.squadron);
        let job_id = lifecycle::job_id(carrier.ship, flag as i32);
        let row = carrier.db.query_one("SELECT due_at,payload FROM game.jobs WHERE job_id=$1", &[&job_id]).await.unwrap();
        let payload: String = row.get("payload");
        let loading: OwnedTask = serde_json::from_str(&payload).unwrap();
        let job = infinity_storage::jobs::Job { id: job_id.clone(), kind: lifecycle::KIND.into(), due_at: loading.deadline, payload };
        assert!(infinity_core::time::filetime_now() < loading.deadline, "the real authored deadline elapsed before early observation");
        assert!(lifecycle::handle(carrier.db.clone(), world.clone(), job.clone()).await.is_err());
        assert!(carrier.db.query_opt("SELECT job_id FROM game.jobs WHERE job_id=$1", &[&job_id]).await.unwrap().is_some());
        assert_ne!(source, bound.squadron);
        fixture::assert_item_notices(&mut received, &[source, bound.squadron]);
        assert!(received.try_recv().is_err());
        let remainder = infinity_service::items::load_items(&carrier.db, &carrier.sde, ItemQuery::Id(source)).await.unwrap().pop().unwrap();
        assert_eq!(remainder.quantity, 1);
        let tube = fighters::tubes::list(&carrier.db, carrier.ship).await.unwrap().pop().unwrap();
        assert_eq!((loading.squadron, loading.revision, loading.started_at, loading.deadline), (bound.squadron, tube.revision, tube.started_at.unwrap(), tube.deadline.unwrap()));
        assert_eq!((&loading.content_namespace, &loading.content_version), (&carrier.namespace, &carrier.version));
        let members = fighters::members::list(&carrier.db, bound.squadron, loading.roster_generation).await.unwrap();
        assert_eq!(members.len(), bound.quantity as usize);
        let initial_resources = fighters::abilities::member_states(&carrier.db, bound.squadron, loading.roster_generation).await.unwrap();
        assert!(!initial_resources.is_empty());
        wait_until(loading.deadline).await;
        lifecycle::handle(carrier.db.clone(), world.clone(), job).await.unwrap();
        assert_eq!(fighters::tubes::list(&carrier.db, carrier.ship).await.unwrap().pop().unwrap().phase, READY);
        tubes::unload(&carrier.identity(), &carrier.db, &world, &carrier.sde, flag).await.unwrap();
        let tube = fighters::tubes::list(&carrier.db, carrier.ship).await.unwrap().pop().unwrap();
        assert_eq!(tube.phase, UNLOADING);
        let row = carrier.db.query_one("SELECT payload FROM game.jobs WHERE job_id=$1", &[&job_id]).await.unwrap();
        let payload: String = row.get("payload");
        let unloading: OwnedTask = serde_json::from_str(&payload).unwrap();
        assert_eq!((unloading.started_at, unloading.deadline, unloading.revision), (tube.started_at.unwrap(), tube.deadline.unwrap(), tube.revision));
        let filler = infinity_storage::dao::items::creation::positioned(&carrier.db, carrier.fighter_type, carrier.owner, carrier.ship, [0.0; 3]).await.unwrap();
        carrier.record(filler);
        carrier.db.execute("UPDATE game.items SET flag_id=$2, singleton=false WHERE item_id=$1", &[&filler, &FLAG_FIGHTER_BAY]).await.unwrap();
        let mut stale = unloading.clone();
        stale.generation -= 1;
        let old = infinity_storage::jobs::Job { id: job_id.clone(), kind: lifecycle::KIND.into(), due_at: unloading.deadline, payload: serde_json::to_string(&stale).unwrap() };
        lifecycle::handle(carrier.db.clone(), world.clone(), old.clone()).await.unwrap();
        assert_eq!(fighters::tubes::list(&carrier.db, carrier.ship).await.unwrap().pop().unwrap(), tube);
        runner = Some(crate::scheduler::runner::start(carrier.db.clone(), world.clone(), vec![crate::scheduler::register(lifecycle::KIND, lifecycle::handle)], settings.clone(), shutdown).unwrap());
        let retried = tokio::time::timeout(std::time::Duration::from_secs(30), async {
            loop {
                let row = carrier.db.query_one("SELECT due_at,payload,state,attempt FROM game.jobs WHERE job_id=$1", &[&job_id]).await.unwrap();
                if row.get::<_, i32>("attempt") > 0 && row.get::<_, String>("state") == "scheduled" { break row; }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        }).await.unwrap();
        assert_ne!(retried.get::<_, i64>("due_at"), unloading.deadline);
        assert_eq!(retried.get::<_, String>("payload"), payload);
        assert_eq!(fighters::tubes::list(&carrier.db, carrier.ship).await.unwrap().pop().unwrap(), tube);
        carrier.db.execute("DELETE FROM game.items WHERE item_id=$1", &[&filler]).await.unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(30), async {
            loop {
                if carrier.db.query_opt("SELECT job_id FROM game.jobs WHERE job_id=$1", &[&job_id]).await.unwrap().is_none() { break; }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        }).await.unwrap();
        let _ = stop.send(true);
        if let Some(handle) = runner.take() { handle.await.unwrap(); }
        let item = infinity_service::items::load_items(&carrier.db, &carrier.sde, ItemQuery::Id(bound.squadron)).await.unwrap().pop().unwrap();
        assert_eq!((item.location_id, item.flag_id, item.singleton, item.quantity), (carrier.ship, FLAG_FIGHTER_BAY, false, bound.quantity));
        fixture::assert_item_notices(&mut received, &[bound.squadron]);
        assert!(received.try_recv().is_err());
        assert!(fighters::read(&carrier.db, bound.squadron).await.unwrap().unwrap().controller_ship_id.is_none());
        assert_eq!(fighters::members::list(&carrier.db, bound.squadron, unloading.roster_generation).await.unwrap(), members);
        assert_eq!(fighters::abilities::member_states(&carrier.db, bound.squadron, unloading.roster_generation).await.unwrap(), initial_resources);
        let complete = infinity_storage::jobs::Job { payload, ..old };
        lifecycle::handle(carrier.db.clone(), world.clone(), complete.clone()).await.unwrap();
        let mut empty = fighters::tubes::list(&carrier.db, carrier.ship).await.unwrap().pop().unwrap();
        let expected_class = empty.class.clone();
        empty.class = if expected_class == "LIGHT" { "HEAVY" } else { "LIGHT" }.into();
        assert_eq!(fighters::tubes::advance(&carrier.db, &empty).await.unwrap().unwrap().class, empty.class);
        let next = tubes::load(&carrier.identity(), &carrier.db, &world, &carrier.sde, bound.squadron, flag, carrier.policy()).await.unwrap();
        assert_eq!(next.squadron, bound.squadron);
        assert_eq!(fighters::tubes::list(&carrier.db, carrier.ship).await.unwrap().pop().unwrap().class, expected_class);
        let successor = carrier.db.query_one("SELECT payload FROM game.jobs WHERE job_id=$1", &[&job_id]).await.unwrap().get::<_, String>("payload");
        lifecycle::handle(carrier.db.clone(), world.clone(), complete).await.unwrap();
        assert_eq!(carrier.db.query_one("SELECT payload FROM game.jobs WHERE job_id=$1", &[&job_id]).await.unwrap().get::<_, String>("payload"), successor);
        let successor_task: OwnedTask = serde_json::from_str(&successor).unwrap();
        wait_until(successor_task.deadline).await;
        lifecycle::handle(carrier.db.clone(), world.clone(), infinity_storage::jobs::Job { id: job_id.clone(), kind: lifecycle::KIND.into(), due_at: successor_task.deadline, payload: successor }).await.unwrap();
        let before_target = fighters::members::list(&carrier.db, bound.squadron, successor_task.roster_generation).await.unwrap();
        let before_resources = fighters::abilities::member_states(&carrier.db, bound.squadron, successor_task.roster_generation).await.unwrap();
        assert_eq!(before_target, members);
        assert_eq!(before_resources, initial_resources);
        let departed = before_target.last().unwrap().clone();
        carrier.db.execute("UPDATE game.items SET quantity=quantity-1 WHERE item_id=$1", &[&bound.squadron]).await.unwrap();
        assert_eq!(fighters::members::remove(&carrier.db, bound.squadron, successor_task.roster_generation, departed.ordinal, departed.member_incarnation, departed.checkpoint_revision).await.unwrap(), 1);
        let survivors = fighters::members::list(&carrier.db, bound.squadron, successor_task.roster_generation).await.unwrap();
        let topup = tubes::load(&carrier.identity(), &carrier.db, &world, &carrier.sde, source, flag, carrier.policy()).await.unwrap();
        assert_eq!((topup.squadron, topup.quantity), (bound.squadron, bound.quantity));
        fixture::assert_item_notices(&mut received, &[bound.squadron, source, bound.squadron]);
        let topped = fighters::members::list(&carrier.db, bound.squadron, successor_task.roster_generation).await.unwrap();
        assert_eq!(&topped[..survivors.len()], survivors.as_slice());
        assert!(topped.iter().any(|member| member.member_incarnation > departed.member_incarnation));
        let row = carrier.db.query_one("SELECT payload FROM game.jobs WHERE job_id=$1", &[&job_id]).await.unwrap();
        let payload: String = row.get("payload");
        let task: OwnedTask = serde_json::from_str(&payload).unwrap();
        assert_eq!(task.control_epoch, successor_task.control_epoch);
        wait_until(task.deadline).await;
        lifecycle::handle(carrier.db.clone(), world.clone(), infinity_storage::jobs::Job { id: job_id.clone(), kind: lifecycle::KIND.into(), due_at: task.deadline, payload }).await.unwrap();
        let donor = infinity_storage::dao::items::creation::positioned(&carrier.db, carrier.fighter_type, carrier.owner, carrier.ship, [0.0; 3]).await.unwrap();
        carrier.record(donor);
        carrier.db.execute("UPDATE game.items SET flag_id=$2, singleton=false, quantity=2 WHERE item_id=$1", &[&donor, &FLAG_FIGHTER_BAY]).await.unwrap();
        let donor_record = fighters::Squadron { item_id: donor, content_namespace: carrier.namespace.clone(), content_version: carrier.version.clone(), roster_generation: 1, controller_ship_id: None, controller_character_id: None, control_epoch: 0, state: "EMPTY".into(), revision: 0 };
        fighters::insert(&carrier.db, &donor_record).await.unwrap();
        let issuance = fighters::members::reserve_incarnations(&carrier.db, donor, 1, 0, 2).await.unwrap().unwrap();
        let definitions = crate::lua::retained_content(&carrier.namespace, &carrier.version).unwrap().fighters().unwrap().clone();
        let spec = definitions.carrier.iter().find(|spec| spec.type_id == carrier.fighter_type).unwrap();
        super::super::inventory::initialize_pristine(&carrier.db, &donor_record, &issuance, spec).await.unwrap();
        let mut donor_members = fighters::members::list(&carrier.db, donor, 1).await.unwrap();
        let donor_resources = fighters::abilities::member_states(&carrier.db, donor, 1).await.unwrap();
        let finite = spec.slots.iter().find(|slot| slot.charges.is_some_and(|cap| cap > 1)).unwrap();
        let moved_incarnation = donor_members.last().unwrap().member_incarnation;
        let now = infinity_core::time::filetime_now();
        carrier.db.execute("UPDATE game.fighter_member_ability_states SET remaining=1,cooldown_start=$4,cooldown_end=$5 WHERE squadron_id=$1 AND roster_generation=1 AND member_incarnation=$2 AND slot=$3", &[&donor, &moved_incarnation, &finite.slot, &now, &now.saturating_add(600_000_000)]).await.unwrap();
        let donor_expected = fighters::abilities::member_states(&carrier.db, donor, 1).await.unwrap();
        let mut old_member = donor_members.last().unwrap().clone();
        old_member.shield = 0.35;
        old_member = fighters::members::checkpoint(&carrier.db, &old_member).await.unwrap().unwrap();
        *donor_members.last_mut().unwrap() = old_member.clone();
        let removed = topped.last().unwrap().clone();
        carrier.db.execute("UPDATE game.items SET quantity=quantity-1 WHERE item_id=$1", &[&bound.squadron]).await.unwrap();
        fighters::members::remove(&carrier.db, bound.squadron, task.roster_generation, removed.ordinal, removed.member_incarnation, removed.checkpoint_revision).await.unwrap();
        let survivors = fighters::members::list(&carrier.db, bound.squadron, task.roster_generation).await.unwrap();
        let survivor_resources = fighters::abilities::member_states(&carrier.db, bound.squadron, task.roster_generation).await.unwrap();
        let donor_topup = tubes::load(&carrier.identity(), &carrier.db, &world, &carrier.sde, donor, flag, carrier.policy()).await.unwrap();
        assert_eq!(donor_topup.quantity, bound.quantity);
        fixture::assert_item_notices(&mut received, &[donor, bound.squadron]);
        let remaining = fighters::members::list(&carrier.db, donor, 1).await.unwrap();
        assert_eq!(remaining, donor_members[..1]);
        let remaining_resources = fighters::abilities::member_states(&carrier.db, donor, 1).await.unwrap();
        assert_eq!(remaining_resources, donor_resources.into_iter().filter(|row| row.member_incarnation != moved_incarnation).collect::<Vec<_>>());
        let target_members = fighters::members::list(&carrier.db, bound.squadron, task.roster_generation).await.unwrap();
        assert_eq!(&target_members[..survivors.len()], survivors.as_slice());
        let relocated = target_members.last().unwrap();
        assert_eq!(relocated.shield, old_member.shield);
        let target_resources = fighters::abilities::member_states(&carrier.db, bound.squadron, task.roster_generation).await.unwrap();
        assert!(survivor_resources.iter().all(|old| target_resources.contains(old)));
        for old in donor_expected.iter().filter(|row| row.member_incarnation == moved_incarnation) {
            let new = target_resources.iter().find(|row| row.member_incarnation == relocated.member_incarnation && row.slot == old.slot).unwrap();
            assert_eq!((new.remaining, new.cooldown_start, new.cooldown_end), (old.remaining, old.cooldown_start, old.cooldown_end));
        }
    }).await;
    let _ = stop.send(true);
    if let Some(runner) = runner { runner.await.unwrap(); }
    world.fighters_drain().await;
    fixture::cleanup(&carrier).await;
    crate::services::tests::fixture::cleanup(&carrier.db, foreign).await.unwrap();
    if let Err(panic) = outcome { std::panic::resume_unwind(panic); }
}

#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL pointing to a dedicated database"]
async fn persisted_partial_split_keeps_member_resources() {
    if fixture::run_isolated(concat!(module_path!(), "::persisted_partial_split_keeps_member_resources")) { return; }
    let carrier = Carrier::create().await;
    let world = carrier.world(&infinity_config::scheduler::SchedulerConfig::default());
    let (notices, mut received) = tokio::sync::mpsc::unbounded_channel();
    world.register_pilot(carrier.owner, notices);
    let outcome = crate::tests::catch_scenario(async {
        let source = carrier.source();
        let quantity = i64::try_from(crate::services::fit::fighters::squadron_size(&carrier.sde, carrier.fighter_type).unwrap()).unwrap() + 1;
        let record = fighters::Squadron { item_id: source, content_namespace: carrier.namespace.clone(), content_version: carrier.version.clone(), roster_generation: 1, controller_ship_id: None, controller_character_id: None, control_epoch: 0, state: "EMPTY".into(), revision: 0 };
        fighters::insert(&carrier.db, &record).await.unwrap();
        let issuance = fighters::members::reserve_incarnations(&carrier.db, source, 1, 0, quantity).await.unwrap().unwrap();
        let definitions = crate::lua::retained_content(&carrier.namespace, &carrier.version).unwrap().fighters().unwrap().clone();
        let spec = definitions.carrier.iter().find(|spec| spec.type_id == carrier.fighter_type).unwrap();
        super::super::inventory::initialize_pristine(&carrier.db, &record, &issuance, spec).await.unwrap();
        let slot = spec.slots.iter().find(|slot| slot.charges.is_some_and(|cap| cap > 1)).unwrap();
        let mut members = fighters::members::list(&carrier.db, source, 1).await.unwrap();
        let moved = members.last_mut().unwrap();
        moved.shield = 0.35;
        *moved = fighters::members::checkpoint(&carrier.db, moved).await.unwrap().unwrap();
        let now = infinity_core::time::filetime_now();
        carrier.db.execute("UPDATE game.fighter_member_ability_states SET remaining=1,cooldown_start=$4,cooldown_end=$5 WHERE squadron_id=$1 AND roster_generation=1 AND member_incarnation=$2 AND slot=$3", &[&source, &moved.member_incarnation, &slot.slot, &now, &now.saturating_add(600_000_000)]).await.unwrap();
        let resources = fighters::abilities::member_states(&carrier.db, source, 1).await.unwrap();
        let result = tubes::load(&carrier.identity(), &carrier.db, &world, &carrier.sde, source, 159, carrier.policy()).await.unwrap();
        carrier.record(result.squadron);
        assert_ne!(result.squadron, source);
        assert_eq!(result.quantity, quantity - 1);
        fixture::assert_item_notices(&mut received, &[source, result.squadron]);
        let remaining = fighters::members::list(&carrier.db, source, 1).await.unwrap();
        assert_eq!(remaining, members[..1]);
        assert_eq!(infinity_service::items::load_items(&carrier.db, &carrier.sde, ItemQuery::Id(source)).await.unwrap()[0].quantity, 1);
        let source_resources = fighters::abilities::member_states(&carrier.db, source, 1).await.unwrap();
        assert_eq!(source_resources, resources.iter().filter(|row| row.member_incarnation == remaining[0].member_incarnation).cloned().collect::<Vec<_>>());
        let target = fighters::members::list(&carrier.db, result.squadron, 1).await.unwrap();
        let target_resources = fighters::abilities::member_states(&carrier.db, result.squadron, 1).await.unwrap();
        assert_eq!(target.len(), result.quantity as usize);
        assert_eq!(target_resources.len(), resources.len() - source_resources.len());
        let destination = infinity_service::items::load_items(&carrier.db, &carrier.sde, ItemQuery::Id(result.squadron)).await.unwrap().pop().unwrap();
        assert_eq!((destination.location_id, destination.flag_id, destination.singleton, destination.quantity), (carrier.ship, 159, true, result.quantity));
        for (old, new) in members[1..].iter().zip(&target) {
            assert_eq!(old.shield, new.shield);
            for old_slot in resources.iter().filter(|row| row.member_incarnation == old.member_incarnation) {
                let new_slot = target_resources.iter().find(|row| row.member_incarnation == new.member_incarnation && row.slot == old_slot.slot).unwrap();
                assert_eq!((new_slot.remaining, new_slot.cooldown_start, new_slot.cooldown_end), (old_slot.remaining, old_slot.cooldown_start, old_slot.cooldown_end));
            }
        }
        let current = fighters::read(&carrier.db, source).await.unwrap().unwrap();
        let next = fighters::members::reserve_incarnations(&carrier.db, source, 1, current.revision, 1).await.unwrap().unwrap();
        assert!(next.first > issuance.first + issuance.count - 1);
        let payload: String = carrier.db.query_one("SELECT payload FROM game.jobs WHERE job_id=$1", &[&lifecycle::job_id(carrier.ship, 159)]).await.unwrap().get("payload");
        let task: OwnedTask = serde_json::from_str(&payload).unwrap();
        assert_eq!((task.squadron, &task.content_namespace, &task.content_version), (result.squadron, &carrier.namespace, &carrier.version));
        assert_eq!(task.deadline, infinity_core::time::filetime_deadline_from_seconds_saturating(task.started_at, definitions.stage_seconds[0]));
    }).await;
    world.fighters_drain().await;
    fixture::cleanup(&carrier).await;
    if let Err(panic) = outcome { std::panic::resume_unwind(panic); }
}

async fn item_view(carrier: &Carrier, id: i64) -> (i64, i32, i64, i64, i32, i64, bool, i64, i64, Option<String>) {
    let item = infinity_service::items::load_items(&carrier.db, &carrier.sde, infinity_storage::dao::items::loading::ItemQuery::Id(id)).await.unwrap().pop().unwrap();
    (item.item_id, item.type_id, item.owner_id, item.location_id, item.flag_id, item.quantity, item.singleton, item.group_id, item.category_id, item.custom_info)
}


#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL pointing to a dedicated database"]
async fn batch_launch_places_one_stack_and_restore_does_not_duplicate_it() {
    if fixture::run_isolated(concat!(module_path!(), "::batch_launch_places_one_stack_and_restore_does_not_duplicate_it")) { return; }
    let carrier = Carrier::create().await;
    let settings = infinity_config::scheduler::SchedulerConfig { retry_base_secs: 1, ..Default::default() };
    let world = carrier.world(&settings);
    let unloaded = carrier.world(&settings);
    let (sender, _notices) = tokio::sync::mpsc::unbounded_channel();
    let saved_progress = std::sync::Mutex::new(None);
    let launched_squadron = std::sync::Mutex::new(None);
    let _pilot = fixture::bind_launch_pilot(&world, &carrier, sender).await;
    let outcome = crate::tests::catch_scenario(async {
        let flag = 159;
        let source = carrier.source();
        let bound = tubes::load(&carrier.identity(), &carrier.db, &world, &carrier.sde, source, flag, carrier.policy()).await.unwrap();
        carrier.record(bound.squadron);
        *launched_squadron.lock().unwrap() = Some(bound.squadron);
        let payload: String = carrier.db.query_one("SELECT payload FROM game.jobs WHERE job_id=$1", &[&lifecycle::job_id(carrier.ship, flag as i32)]).await.unwrap().get("payload");
        let loading: OwnedTask = serde_json::from_str(&payload).unwrap();
        wait_until(loading.deadline).await;
        lifecycle::handle(carrier.db.clone(), world.clone(), infinity_storage::jobs::Job { id: lifecycle::job_id(carrier.ship, flag as i32), kind: lifecycle::KIND.into(), due_at: loading.deadline, payload }).await.unwrap();
        let ready = fighters::read(&carrier.db, bound.squadron).await.unwrap().unwrap();
        let definitions = crate::lua::retained_content(&ready.content_namespace, &ready.content_version).unwrap().fighters().unwrap().clone();
        let spec = definitions.carrier.iter().find(|spec| spec.type_id == carrier.fighter_type).unwrap();
        let finite_slot = spec.slots.iter().find(|slot| slot.charges.is_some_and(|count| count > 1)).unwrap().slot;
        let mut roster = fighters::members::list(&carrier.db, bound.squadron, ready.roster_generation).await.unwrap();
        assert!(roster.len() > 1);
        roster.sort_by_key(|member| member.ordinal);
        let first = fighters::members::checkpoint(&carrier.db, &fighters::members::Member { shield: 0.35, ..roster[0].clone() }).await.unwrap().unwrap();
        let second = fighters::members::checkpoint(&carrier.db, &fighters::members::Member { shield: 0.8, ..roster[1].clone() }).await.unwrap().unwrap();
        let now = infinity_core::time::filetime_now();
        let end = now.saturating_add(600_000_000);
        carrier.db.execute("UPDATE game.fighter_member_ability_states SET remaining=1, cooldown_start=$5, cooldown_end=$6 WHERE squadron_id=$1 AND roster_generation=$2 AND member_incarnation=$3 AND slot=$4", &[&bound.squadron, &ready.roster_generation, &first.member_incarnation, &finite_slot, &now, &end]).await.unwrap();
        carrier.db.execute("UPDATE game.fighter_member_ability_states SET remaining=2, cooldown_start=NULL, cooldown_end=NULL WHERE squadron_id=$1 AND roster_generation=$2 AND member_incarnation=$3 AND slot=$4", &[&bound.squadron, &ready.roster_generation, &second.member_incarnation, &finite_slot]).await.unwrap();
        *saved_progress.lock().unwrap() = Some((finite_slot, now, end, first.member_incarnation, first.shield, first.checkpoint_revision, second.member_incarnation, second.shield, second.checkpoint_revision));
        world.system(carrier.system).await.unwrap();
        let rejected = flag + 1;
        let results = tubes::launch(&carrier.identity(), &carrier.db, &world, &carrier.sde, &[flag, rejected, flag]).await.unwrap();
        assert_eq!(results.iter().map(|result| (result.tube, result.bound.map(|bound| bound.squadron))).collect::<Vec<_>>(), vec![(flag, Some(bound.squadron)), (rejected, None), (flag, Some(bound.squadron))]);
        let before = infinity_service::items::load_items(&carrier.db, &carrier.sde, infinity_storage::dao::items::loading::ItemQuery::Id(source)).await.unwrap().pop().unwrap();
        let tube = fighters::tubes::list(&carrier.db, carrier.ship).await.unwrap().into_iter().find(|row| row.tube_flag == flag as i32).unwrap();
        assert_eq!(tube.phase, crate::space::fighters::tubes::LAUNCHING);
        let launched: OwnedTask = serde_json::from_str(&carrier.db.query_one("SELECT payload FROM game.jobs WHERE job_id=$1", &[&lifecycle::job_id(carrier.ship, flag as i32)]).await.unwrap().get::<_, String>("payload")).unwrap();
        assert!(infinity_core::time::filetime_now() < launched.deadline);
        assert!(unloaded.with(carrier.system, |_| ()).await.is_none());
        let early = lifecycle::handle(carrier.db.clone(), unloaded.clone(), infinity_storage::jobs::Job { id: lifecycle::job_id(carrier.ship, flag as i32), kind: lifecycle::KIND.into(), due_at: launched.deadline, payload: serde_json::to_string(&launched).unwrap() }).await.unwrap_err();
        assert_eq!(early.to_string(), "fighter tube task is not due");
        assert_eq!(fighters::tubes::list(&carrier.db, carrier.ship).await.unwrap().into_iter().find(|row| row.tube_flag == flag as i32).unwrap(), tube);
        let mut stale = launched.clone();
        stale.generation -= 1;
        lifecycle::handle(carrier.db.clone(), unloaded.clone(), infinity_storage::jobs::Job { id: lifecycle::job_id(carrier.ship, flag as i32), kind: lifecycle::KIND.into(), due_at: launched.deadline, payload: serde_json::to_string(&stale).unwrap() }).await.unwrap();
        assert_eq!(fighters::tubes::list(&carrier.db, carrier.ship).await.unwrap().into_iter().find(|row| row.tube_flag == flag as i32).unwrap(), tube);
        assert!(unloaded.with(carrier.system, |_| ()).await.is_none());
        wait_until(launched.deadline).await;
        lifecycle::handle(carrier.db.clone(), world.clone(), infinity_storage::jobs::Job { id: lifecycle::job_id(carrier.ship, flag as i32), kind: lifecycle::KIND.into(), due_at: launched.deadline, payload: serde_json::to_string(&launched).unwrap() }).await.unwrap();
        let placed = carrier.db.query_one("SELECT location_id, flag_id, quantity, x, y, z FROM game.items WHERE item_id=$1", &[&bound.squadron]).await.unwrap();
        assert_eq!((placed.get::<_, i64>("location_id"), placed.get::<_, i32>("flag_id"), placed.get::<_, i64>("quantity")), (carrier.system, 0, bound.quantity));
        assert!(placed.get::<_, f64>("x").is_finite() && placed.get::<_, f64>("y").is_finite() && placed.get::<_, f64>("z").is_finite());
        let after = infinity_service::items::load_items(&carrier.db, &carrier.sde, infinity_storage::dao::items::loading::ItemQuery::Id(source)).await.unwrap().pop().unwrap();
        assert_eq!((after.quantity, after.flag_id), (before.quantity, before.flag_id));
        let installed = world.with(carrier.system, { let id = bound.squadron; move |system| system.installed_squadron(id).map(|(squadron, key, _)| (key, squadron.members().len())) }).await.unwrap();
        assert_eq!(installed, Some((infinity_dogma::Key::Drone(bound.squadron), bound.quantity as usize)));
        lifecycle::handle(carrier.db.clone(), world.clone(), infinity_storage::jobs::Job { id: lifecycle::job_id(carrier.ship, flag as i32), kind: lifecycle::KIND.into(), due_at: launched.deadline, payload: serde_json::to_string(&launched).unwrap() }).await.unwrap();
        assert_eq!(carrier.db.query_one("SELECT count(*) AS count FROM game.items WHERE item_id=$1", &[&bound.squadron]).await.unwrap().get::<_, i64>("count"), 1);
    }).await;
    unloaded.fighters_drain().await;
    world.fighters_drain().await;
    drop(world);
    let cold_outcome = if outcome.is_ok() { crate::tests::catch_scenario(async {
        let squadron = launched_squadron.lock().unwrap().unwrap();
        let cold = carrier.world(&settings);
        assert!(cold.system(carrier.system).await.is_ok());
        let dormant = cold.with(carrier.system, move |system| system.control_snapshot(squadron).map(|control| control.controller)).await.unwrap();
        assert_eq!(dormant, Some(None));
        let (slot_id, started_at, ends_at, first_incarnation, first_fraction, first_revision, second_incarnation, second_fraction, second_revision) = saved_progress.lock().unwrap().expect("ready roster seed");
        let restored = cold.with(carrier.system, { let id = squadron; move |system| system.installed_squadron(id).map(|(squadron_health, key, _)| {
            let first = squadron_health.members().iter().find(|member| member.incarnation == first_incarnation).unwrap();
            let second = squadron_health.members().iter().find(|member| member.incarnation == second_incarnation).unwrap();
            let index = usize::try_from(slot_id).unwrap();
            (key, first.fraction(), first.checkpoint_revision, first.slots[index], second.fraction(), second.checkpoint_revision, second.slots[index])
        }) }).await.unwrap().unwrap();
        assert_eq!(restored.0, infinity_dogma::Key::Drone(squadron));
        assert!((restored.1 - first_fraction).abs() < 1e-9);
        assert_eq!(restored.2, first_revision);
        assert_eq!(restored.3, Some(crate::space::fighters::resources::MemberSlot { remaining: Some(1), cooldown: Some(crate::space::fighters::resources::Cooldown { started_at, ends_at }) }));
        assert!((restored.4 - second_fraction).abs() < 1e-9);
        assert_eq!(restored.5, second_revision);
        assert_eq!(restored.6, Some(crate::space::fighters::resources::MemberSlot { remaining: Some(2), cooldown: None }));
        cold.fighters_drain().await;
        drop(cold);
        carrier.db.execute("DELETE FROM game.fighter_members WHERE squadron_id=$1", &[&squadron]).await.unwrap();
        let conflict = carrier.world(&settings);
        assert!(conflict.system(carrier.system).await.is_err());
        assert!(conflict.with(carrier.system, |_| ()).await.is_none());
    }).await } else { Ok(()) };
    fixture::cleanup(&carrier).await;
    if let Err(panic) = outcome { std::panic::resume_unwind(panic); }
    if let Err(panic) = cold_outcome { std::panic::resume_unwind(panic); }
}

#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL pointing to a dedicated database"]
async fn missing_skill_refuses_one_ready_tube_and_launches_the_next() {
    if fixture::run_isolated(concat!(module_path!(), "::missing_skill_refuses_one_ready_tube_and_launches_the_next")) { return; }
    let carrier = Carrier::create().await;
    let settings = infinity_config::scheduler::SchedulerConfig { retry_base_secs: 1, ..Default::default() };
    let world = carrier.world(&settings);
    let (sender, _notices) = tokio::sync::mpsc::unbounded_channel();
    let _pilot = fixture::bind_launch_pilot(&world, &carrier, sender).await;
    let outcome = crate::tests::catch_scenario(async {
        let definitions = crate::lua::retained_content(&carrier.namespace, &carrier.version).unwrap().fighters().unwrap().clone();
        let primary = infinity_social::skills::requirements::requirements(&carrier.sde, carrier.fighter_type).collect::<Vec<_>>();
        let primary_size = crate::services::fit::fighters::squadron_size(&carrier.sde, carrier.fighter_type).unwrap();
        let (other, skill, other_size) = definitions.carrier.iter().find_map(|spec| {
            if spec.type_id == carrier.fighter_type { return None; }
            let size = crate::services::fit::fighters::squadron_size(&carrier.sde, spec.type_id)?;
            if size <= 1 || crate::services::fit::fighters::class_of(&carrier.sde, spec.type_id).is_none() { return None; }
            let requirements = infinity_social::skills::requirements::requirements(&carrier.sde, spec.type_id).collect::<Vec<_>>();
            requirements.into_iter().find(|(required, level)| primary.iter().all(|(known, known_level)| known != required || known_level < level)).map(|(required, _)| (spec.type_id, required, size))
        }).expect("retained fighter types do not distinguish one skill");
        let legal_level = primary.iter().find(|(known, _)| *known == skill).map(|(_, level)| *level).unwrap_or(0);
        assert!(primary_size > 1);
        let other_class = crate::services::fit::fighters::class_of(&carrier.sde, other).unwrap();
        let primary_class = crate::services::fit::fighters::class_of(&carrier.sde, carrier.fighter_type).unwrap();
        let quantity = 1_i64;
        let capacity = infinity_service::item_volume::item_volume(&carrier.sde, carrier.fighter_type, false, quantity, None).unwrap() + infinity_service::item_volume::item_volume(&carrier.sde, other, false, quantity, None).unwrap();
        let slot = |class| if other_class == class || primary_class == class { if other_class == primary_class { 2.0 } else { 1.0 } } else { 0.0 };
        for (name, value) in [("fighterCapacity", capacity), ("fighterTubes", 2.0), ("fighterLightSlots", slot(crate::services::fit::fighters::FighterClass::Light)), ("fighterSupportSlots", slot(crate::services::fit::fighters::FighterClass::Support)), ("fighterHeavySlots", slot(crate::services::fit::fighters::FighterClass::Heavy))] {
            let attribute = carrier.sde.dogma.attributes_by_name(name).next().unwrap().attribute_id;
            assert!(infinity_storage::dao::items::dogma::set_override(&carrier.db, carrier.ship, attribute, value).await.unwrap());
        }
        carrier.db.execute("UPDATE game.items SET quantity=$2 WHERE item_id=$1", &[&carrier.source(), &quantity]).await.unwrap();
        let second = infinity_storage::dao::items::creation::positioned(&carrier.db, other, carrier.owner, carrier.ship, [0.0; 3]).await.unwrap();
        carrier.db.execute("UPDATE game.items SET flag_id=$2, singleton=false, quantity=$3 WHERE item_id=$1", &[&second, &infinity_core::consts::FLAG_FIGHTER_BAY, &quantity]).await.unwrap();
        carrier.record(second);
        let mut required = std::collections::BTreeMap::from_iter(primary);
        for (id, level) in infinity_social::skills::requirements::requirements(&carrier.sde, other) { required.entry(id).and_modify(|known| *known = (*known).max(level)).or_insert(level); }
        for (id, level) in required { carrier.set_skill(id, level).await; }
        let rejected_flag = 159_i64;
        let legal_flag = 160_i64;
        let rejected = tubes::load(&carrier.identity(), &carrier.db, &world, &carrier.sde, second, rejected_flag, carrier.policy()).await.unwrap();
        let legal = tubes::load(&carrier.identity(), &carrier.db, &world, &carrier.sde, carrier.source(), legal_flag, carrier.policy()).await.unwrap();
        carrier.record(rejected.squadron);
        carrier.record(legal.squadron);
        for (flag, bound) in [(rejected_flag, rejected), (legal_flag, legal)] {
            let payload: String = carrier.db.query_one("SELECT payload FROM game.jobs WHERE job_id=$1", &[&lifecycle::job_id(carrier.ship, flag as i32)]).await.unwrap().get("payload");
            let loading: OwnedTask = serde_json::from_str(&payload).unwrap();
            wait_until(loading.deadline).await;
            lifecycle::handle(carrier.db.clone(), world.clone(), infinity_storage::jobs::Job { id: lifecycle::job_id(carrier.ship, flag as i32), kind: lifecycle::KIND.into(), due_at: loading.deadline, payload }).await.unwrap();
            assert_eq!(fighters::read(&carrier.db, bound.squadron).await.unwrap().unwrap().state, crate::space::fighters::tubes::READY);
        }
        carrier.set_skill(skill, legal_level).await;
        let before_tube = fighters::tubes::list(&carrier.db, carrier.ship).await.unwrap().into_iter().find(|row| row.tube_flag == rejected_flag as i32).unwrap();
        let before_record = fighters::read(&carrier.db, rejected.squadron).await.unwrap().unwrap();
        let before_item = item_view(&carrier, rejected.squadron).await;
        let before_members = fighters::members::list(&carrier.db, rejected.squadron, before_record.roster_generation).await.unwrap();
        let before_resources = fighters::abilities::member_states(&carrier.db, rejected.squadron, before_record.roster_generation).await.unwrap();
        let legal_ready = fighters::read(&carrier.db, legal.squadron).await.unwrap().unwrap();
        let legal_tube = fighters::tubes::list(&carrier.db, carrier.ship).await.unwrap().into_iter().find(|row| row.tube_flag == legal_flag as i32).unwrap();
        let legal_members = fighters::members::list(&carrier.db, legal.squadron, legal_ready.roster_generation).await.unwrap();
        let legal_resources = fighters::abilities::member_states(&carrier.db, legal.squadron, legal_ready.roster_generation).await.unwrap();
        let rejected_snapshot = async || (fighters::tubes::list(&carrier.db, carrier.ship).await.unwrap().into_iter().find(|row| row.tube_flag == rejected_flag as i32).unwrap(), fighters::read(&carrier.db, rejected.squadron).await.unwrap().unwrap(), item_view(&carrier, rejected.squadron).await, fighters::members::list(&carrier.db, rejected.squadron, before_record.roster_generation).await.unwrap(), fighters::abilities::member_states(&carrier.db, rejected.squadron, before_record.roster_generation).await.unwrap());
        let check_rejected = async |tube, record, item, members, resources| {
            assert_eq!(tube, before_tube); assert_eq!(record, before_record); assert_eq!(item, before_item); assert_eq!(members, before_members); assert_eq!(resources, before_resources);
            assert!(carrier.db.query_opt("SELECT 1 FROM game.jobs WHERE job_id=$1", &[&lifecycle::job_id(carrier.ship, rejected_flag as i32)]).await.unwrap().is_none());
            assert!(world.with(carrier.system, { let id = rejected.squadron; move |system| system.ball(id).is_none() }).await.unwrap());
        };
        let installed_view = async || world.with(carrier.system, { let id = legal.squadron; move |system| system.installed_squadron(id).map(|(squadron, _, _)| squadron.members().iter().map(|member| (system.ball(id).is_some(), member.ordinal, member.roster_generation, member.incarnation, member.checkpoint_revision, member.fraction(), member.slots.iter().enumerate().filter_map(|(slot, value)| value.map(|resource| (slot as i16, resource.remaining, resource.cooldown.map(|cooldown| cooldown.started_at), resource.cooldown.map(|cooldown| cooldown.ends_at)))).collect::<Vec<_>>())).collect::<Vec<_>>()) }).await.unwrap();
        world.system(carrier.system).await.unwrap();
        { let (tube, record, item, members, resources) = rejected_snapshot().await; check_rejected(tube, record, item, members, resources).await; }
        let results = tubes::launch(&carrier.identity(), &carrier.db, &world, &carrier.sde, &[rejected_flag, legal_flag, legal_flag, legal_flag + 1]).await.unwrap();
        assert_eq!(results.iter().map(|result| (result.tube, result.bound)).collect::<Vec<_>>(), vec![(rejected_flag, None), (legal_flag, Some(legal)), (legal_flag, Some(legal)), (legal_flag + 1, None)]);
        assert!(rejected.quantity > 0 && rejected.quantity < i64::try_from(other_size).unwrap() && legal.quantity > 0 && legal.quantity < i64::try_from(primary_size).unwrap());
        let launching = fighters::tubes::list(&carrier.db, carrier.ship).await.unwrap().into_iter().find(|row| row.tube_flag == legal_flag as i32).unwrap();
        assert_eq!((launching.phase.as_str(), launching.generation, launching.task.as_deref()), (crate::space::fighters::tubes::LAUNCHING, legal_tube.generation + 1, Some("launch")));
        let launched: OwnedTask = serde_json::from_str(&carrier.db.query_one("SELECT payload FROM game.jobs WHERE job_id=$1", &[&lifecycle::job_id(carrier.ship, legal_flag as i32)]).await.unwrap().get::<_, String>("payload")).unwrap();
        assert_eq!((launched.squadron, launched.generation, launched.revision), (legal.squadron, launching.generation, launching.revision));
        { let (tube, record, item, members, resources) = rejected_snapshot().await; check_rejected(tube, record, item, members, resources).await; }
        wait_until(launched.deadline).await;
        lifecycle::handle(carrier.db.clone(), world.clone(), infinity_storage::jobs::Job { id: lifecycle::job_id(carrier.ship, legal_flag as i32), kind: lifecycle::KIND.into(), due_at: launched.deadline, payload: serde_json::to_string(&launched).unwrap() }).await.unwrap();
        let placed = carrier.db.query_one("SELECT location_id, flag_id, quantity FROM game.items WHERE item_id=$1", &[&legal.squadron]).await.unwrap();
        assert_eq!((placed.get::<_, i64>("location_id"), placed.get::<_, i32>("flag_id"), placed.get::<_, i64>("quantity")), (carrier.system, 0, legal.quantity));
        let installed = installed_view().await;
        let expected = legal_members.iter().map(|member| (true, member.ordinal as u8, member.roster_generation, member.member_incarnation, member.checkpoint_revision, member.shield, legal_resources.iter().filter(|row| row.member_incarnation == member.member_incarnation).map(|row| (row.slot, row.remaining, row.cooldown_start, row.cooldown_end)).collect::<Vec<_>>())).collect::<Vec<_>>();
        assert_eq!(installed, Some(expected));
        lifecycle::handle(carrier.db.clone(), world.clone(), infinity_storage::jobs::Job { id: lifecycle::job_id(carrier.ship, legal_flag as i32), kind: lifecycle::KIND.into(), due_at: launched.deadline, payload: serde_json::to_string(&launched).unwrap() }).await.unwrap();
        assert_eq!(carrier.db.query_one("SELECT count(*) AS count FROM game.items WHERE item_id=$1", &[&legal.squadron]).await.unwrap().get::<_, i64>("count"), 1);
        assert_eq!(installed, installed_view().await);
        { let (tube, record, item, members, resources) = rejected_snapshot().await; check_rejected(tube, record, item, members, resources).await; }
    }).await;
    world.fighters_drain().await;
    fixture::cleanup(&carrier).await;
    if let Err(panic) = outcome { std::panic::resume_unwind(panic); }
}

