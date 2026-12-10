//! Real carrier loss conservation, independent of recoverable-hull policy.
use super::*;

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with real SDE and matching published fighter/loss content; run serially"]
async fn carrier_loss_conserves_members_and_reloads_survivor() {
    crate::tests::init_config();
    let db = Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = Arc::new(crate::sde::load(&db).await.unwrap());
    let fixture = crate::services::tests::fixture::create(&db).await.unwrap();
    let character = fixture.character;
    let mut created = Vec::new();
    let world = crate::space::World::new(db.clone(), sde.clone(), 1);
    world.fighters().initialize_retry(1).unwrap();
    let result = catch_scenario(async {
        set_home(&db, &sde, character).await;
        let system = sde.map.systems().next().unwrap().solar_system_id;
        let mut config = infinity_config::Config::load(std::mem::size_of::<crate::dao::mining_ledger::progress::ProgressLog>()).expect("matching published fighter/loss content");
        config.lua.enabled = true;
        config.lua.scripts_dir = format!("{}/lua", env!("CARGO_MANIFEST_DIR"));
        assert!(config.lua.content_data_dir.as_ref().is_some_and(|dir| !dir.is_empty()));
        crate::services::tests::fixture::start_content_host(&config, &db, &sde, &world).await;
        let hull = crate::services::tests::fixture::fighter_carrier_type(
            &sde, crate::services::fit::fighters::FighterClass::Light, 3);
        let root = creation::positioned(&db, hull, character, system, [0.0; 3]).await.unwrap();
        created.push(root);
        selection::set_ship(&db, character, root).await.unwrap();
        db.execute("UPDATE game.characters SET solar_system_id=$2, station_id=NULL WHERE character_id=$1", &[&character, &system]).await.unwrap();
        let fighter_policy = crate::lua::content_policy(crate::lua::content::fighters::NAMESPACE).unwrap();
        let spec = fighter_policy.fighters().unwrap().carrier.iter().find(|spec| spec.class_name == "LIGHT"
            && crate::services::fit::fighters::squadron_size(&sde, spec.type_id).is_some_and(|size| size >= 3)
            && spec.slots.iter().any(|slot| slot.charges.is_some_and(|cap| cap > 2))).unwrap();
        for (skill, level) in infinity_social::skills::requirements::requirements(&sde, spec.type_id) {
            let rank = infinity_social::skills::training::skill_type(&sde, skill).rank;
            infinity_storage::dao::skills::training::set_level(&db, character, skill, level,
                infinity_social::skills::formulas::sp_for_level(rank, i64::from(level))).await.unwrap();
        }
        let squadron = item_in(&db, spec.type_id, character, root, 159, 3, true).await;
        let doomed = item_in(&db, spec.type_id, character, root, 160, 1, true).await;
        let external = creation::positioned(&db, spec.type_id, character, root, [0.0; 3]).await.unwrap();
        db.execute("UPDATE game.items SET flag_id=161 WHERE item_id=$1", &[&external]).await.unwrap();
        created.extend([squadron, doomed, external]);
        let at = infinity_core::time::filetime_now();
        for (id, count, flag) in [(squadron, 3, 159), (doomed, 1, 160), (external, 1, 161)] {
            infinity_storage::dao::fighters::insert(&db, &infinity_storage::dao::fighters::Squadron { item_id: id,
                content_namespace: fighter_policy.namespace().into(), content_version: fighter_policy.version().into(),
                roster_generation: 1, controller_ship_id: Some(root), controller_character_id: Some(character),
                control_epoch: 1, state: "READY".into(), revision: 0 }).await.unwrap();
            let issued = infinity_storage::dao::fighters::members::reserve_incarnations(&db, id, 1, 0, count).await.unwrap().unwrap();
            for slot in &spec.slots {
                infinity_storage::dao::fighters::abilities::insert(&db, &infinity_storage::dao::fighters::abilities::Ability {
                    squadron_id: id, slot: slot.slot, incarnation: 1, revision: 0 }).await.unwrap();
            }
            for ordinal in 0..count {
                let incarnation = issued.first + ordinal;
                infinity_storage::dao::fighters::members::insert(&db, &infinity_storage::dao::fighters::members::Member {
                    squadron_id: id, roster_generation: 1, ordinal: ordinal as i32, member_incarnation: incarnation,
                    shield: 0.2 + ordinal as f64 * 0.3, checkpoint_revision: ordinal }).await.unwrap();
                for slot in &spec.slots {
                    infinity_storage::dao::fighters::abilities::insert_member_states(&db, &[infinity_storage::dao::fighters::abilities::MemberAbility {
                        squadron_id: id, roster_generation: 1, member_incarnation: incarnation, slot: slot.slot,
                        remaining: slot.charges.map(|cap| i64::from(cap).min(ordinal + 1)),
                        cooldown_start: slot.cooldown_seconds.map(|_| at),
                        cooldown_end: slot.cooldown_seconds.map(|_| at + 600_000_000),
                    }]).await.unwrap();
                }
            }
            infinity_storage::dao::fighters::tubes::insert(&db, &infinity_storage::dao::fighters::tubes::Tube {
                controller_ship_id: root, tube_flag: flag, squadron_id: Some(id), class: "LIGHT".into(),
                task: None, phase: "READY".into(), generation: 1, started_at: None, deadline: None, revision: 0 }).await.unwrap();
        }
        let member_before = infinity_storage::dao::fighters::members::list(&db, squadron, 1).await.unwrap();
        let slots_before = infinity_storage::dao::fighters::abilities::member_states(&db, squadron, 1).await.unwrap();
        let doomed_before = infinity_storage::dao::fighters::members::list(&db, doomed, 1).await.unwrap();
        let external_members = infinity_storage::dao::fighters::members::list(&db, external, 1).await.unwrap();
        let external_slots = infinity_storage::dao::fighters::abilities::member_states(&db, external, 1).await.unwrap();
        let mut input = loss_input(root, character, hull);
        let probability = input.pending.prepare_policy().unwrap().ship_loss().unwrap().drop_probability();
        Arc::get_mut(&mut input.pending).unwrap().drop_seed = (0..10_000).find(|&seed|
            super::super::super::drops::dropped_units(seed, squadron as u64, 3, probability) == 1
                && super::super::super::drops::dropped_units(seed, doomed as u64, 1, probability) == 0).expect("frozen partial and full fighter loss");
        let (sender, _notices) = tokio::sync::mpsc::unbounded_channel();
        world.register_pilot(character, sender.clone());
        let _pilot = world.bind_pilot(character, sender, None, None).unwrap();
        world.set_online_session(character, Some(infinity_core::session::OnlineSession { corp_account_key: None,
            character_id: character, user_id: Some(fixture.account), session_id: 1,
            ship_id: Some(root), station_id: None, system_id: Some(system), corporation_id: Some(1),
            alliance_id: None, faction_id: None, fleet_id: None, role: 0, corporation_role: 0,
        }));
        world.system(system).await.unwrap();
        let position = world.with(system, {
            let sde = sde.clone();
            move |actor| actor.balls()
                .filter(|ball| sde.types.get(ball.type_id).and_then(|kind| kind.group_id) == Some(infinity_core::consts::GROUP_SUN))
                .min_by_key(|ball| ball.id).and_then(|sun| actor.warp_in(sun.id))
        }).await.unwrap().expect("sun warp-in point");
        assert!(infinity_storage::dao::items::boarding::position_moved(&db, root, character, system, position).await.unwrap());
        let row = infinity_storage::dao::items::space_ships::FreeShip { item_id: root, type_id: hull, owner_id: character, corporation_id: 1, alliance_id: -1, pos: position };
        let cold = crate::services::crimewatch::law::LawCold::acquire(&world).await;
        let mut prepared = crate::services::ship::balls::piloted(&db, sde.clone(), &row, character, 0.0).await.unwrap();
        crate::services::ship::balls::bind_law(&mut prepared, &world, &cold).await.unwrap();
        world.with(system, move |actor| prepared.install(actor, |actor, ball| actor.add_ship(ball))).await.unwrap();
        drop(cold);
        let identity = Identity { char_id: character, corp_id: 1, ship_id: Some(root), station_id: None, system_id: Some(system) };
        let launched = crate::services::fighters::launch(&identity, &db, &world, &sde, &[161]).await.unwrap();
        assert_eq!(launched.len(), 1);
        assert_eq!(launched[0].bound.as_ref().map(|bound| bound.squadron), Some(external));
        let job_id = crate::services::fighters::lifecycle::job_id(root, 161);
        let job_row = db.query_one("SELECT kind,due_at,payload FROM game.jobs WHERE job_id=$1", &[&job_id]).await.unwrap();
        let payload: String = job_row.get("payload");
        let task: crate::services::fighters::lifecycle::OwnedTask = serde_json::from_str(&payload).unwrap();
        while infinity_core::time::filetime_now() < task.deadline {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        crate::services::fighters::lifecycle::handle(db.clone(), world.clone(), infinity_storage::jobs::Job {
            id: job_id, kind: job_row.get("kind"), due_at: job_row.get("due_at"), payload,
        }).await.unwrap();
        let external_binding = infinity_storage::dao::fighters::read(&db, external).await.unwrap().unwrap();
        let control = world.with(system, move |actor| {
            (actor.installed_squadron(external).is_some(),
                actor.control_snapshot(external).and_then(|control| control.controller),
                actor.installed_squadron(external).and_then(|(health, _, _)| health.identity()).and_then(|identity| identity.controller_ship))
        }).await.unwrap();
        assert!(control.0);
        assert_eq!(control.1, Some(root));
        assert_eq!(control.2, Some(root));
        let hit = world.with(system, move |actor| actor.apply_damage(root, [0.0; 4], DamageSource {
            force_origin: Some(infinity_service::facts::FactOrigin::Gm), ..Default::default()
        }, true)).await.unwrap().unwrap().expect("native carrier damage outcome");
        let lethal = hit.first_lethal.expect("native carrier dying fence");
        let new_condition = hit.new;
        input.position = lethal.position;
        input.lethal_at = lethal.lethal_at;
        input.victim = lethal.victim;
        input.context = lethal.victim_context;
        input.conflict = lethal.conflict;
        input.source = lethal.source.clone();
        Arc::get_mut(&mut input.pending).unwrap().new_condition = new_condition;
        input.pending.prepare_killmarks(&input, &sde, false).unwrap();
        let outcome = db.transaction(|tx, outbox: &mut Outbox<OnlineChanged>| {
            let sde = sde.clone();
            let input = input.clone();
            let identity = identity.clone();
            Box::pin(async move {
                let prepared = prepare_player_loss(tx, &sde, &identity, &input, None, &Default::default(), outbox, None).await?.expect("real carrier loss");
                destroy_ship_in_transaction(tx, outbox, &identity, &sde, &input, prepared, None, &[], &[])
                    .await.map(|(outcome, _)| outcome)
            })
        }, |outcome, _| async move { Ok::<_, CallError>(outcome) }).await.unwrap();
        assert!(outcome.is_some(), "piloted loss must produce a capsule outcome");
        assert!(publish_loss(&identity, &db, &world, &sde, outcome.clone().unwrap(),
            lethal.token, lethal.generation, lethal.expected_online_session.clone()).await.unwrap());
        let debris = infinity_storage::dao::items::persistent_debris::by_source(&db, root).await.unwrap().unwrap();
        let saved = load_items(&db, &sde, ItemQuery::Id(squadron)).await.unwrap().pop().unwrap();
        assert_eq!((saved.quantity, saved.location_id, saved.flag_id), (1, debris.root, FLAG_CARGO));
        let survivors = infinity_storage::dao::fighters::members::list(&db, squadron, 1).await.unwrap();
        assert_eq!(survivors, member_before[..1]);
        let survivor_slots = slots_before.into_iter().filter(|slot| slot.member_incarnation == survivors[0].member_incarnation).collect::<Vec<_>>();
        assert_eq!(infinity_storage::dao::fighters::abilities::member_states(&db, squadron, 1).await.unwrap(), survivor_slots);
        for member in member_before.iter().skip(1).chain(&doomed_before) {
            assert!(infinity_storage::dao::fighters::losses::settled(&db, member.squadron_id, 1, member.member_incarnation).await.unwrap());
        }
        assert!(infinity_storage::dao::fighters::read(&db, doomed).await.unwrap().is_none());
        let detached = infinity_storage::dao::fighters::read(&db, squadron).await.unwrap().unwrap();
        assert!(detached.controller_ship_id.is_none() && detached.controller_character_id.is_none());
        assert_eq!(infinity_storage::dao::items::fighters::tube_count(&db, squadron).await.unwrap(), 0);
        let detached_external = infinity_storage::dao::fighters::read(&db, external).await.unwrap().unwrap();
        assert!(detached_external.controller_ship_id.is_none() && detached_external.controller_character_id.is_none());
        assert_eq!(detached_external.state, "INSPACE");
        assert_eq!(detached_external.control_epoch, external_binding.control_epoch.checked_add(1).unwrap());
        assert_eq!(detached_external.revision, external_binding.revision.checked_add(1).unwrap());
        let hot = world.with(system, move |actor| {
            let control = actor.control_snapshot(external)?;
            let (health, _, _) = actor.installed_squadron(external)?;
            let entry = health.checkpoint_authority();
            let identity = health.identity()?;
            Some((control.controller, control.controller_owner, identity.controller_ship,
                entry.control_epoch, entry.squadron_revision))
        }).await.unwrap().expect("hot external identity and control");
        assert_eq!(hot, (None, None, None, detached_external.control_epoch, detached_external.revision));
        assert_eq!(infinity_storage::dao::fighters::members::list(&db, external, 1).await.unwrap(), external_members);
        assert_eq!(infinity_storage::dao::fighters::abilities::member_states(&db, external, 1).await.unwrap(), external_slots);
        let cold = crate::space::World::new(db.clone(), sde.clone(), 1);
        cold.fighters().initialize_retry(1).unwrap();
        cold.system(system).await.unwrap();
        let finite = spec.slots.iter().find(|slot| slot.charges.is_some()).unwrap().slot as usize;
        let cold_member = cold.with(system, move |actor| {
            let (health, _, _) = actor.installed_squadron(external)?;
            let member = health.members().first()?;
            Some((health.members().len(), member.incarnation, member.fraction(), member.slots.get(finite).copied().flatten()))
        }).await.unwrap().expect("cold external member");
        assert_eq!(cold_member.0, 1);
        assert_eq!((cold_member.1, cold_member.3.expect("cold finite slot").remaining), (external_members[0].member_incarnation, Some(1)));
        assert!((cold_member.2 - external_members[0].shield).abs() < 1e-9);
        cold.fighters_drain().await;
        let blob: String = db.query_one("SELECT blob FROM game.killmails WHERE victim_item_id=$1", &[&root]).await.unwrap().get("blob");
        assert_eq!(crate::services::tests::fixture::loss_report_quantities(&blob, true).get(&spec.type_id), Some(&4));
        assert_eq!(crate::services::tests::fixture::loss_report_quantities(&blob, false).get(&spec.type_id), Some(&1));
        // Take the surviving physical item into another real carrier and run
        // the actual load preparation; it must not issue pristine replacements.
        let next_carrier = creation::positioned(&db, hull, character, system, [0.0; 3]).await.unwrap();
        db.execute("UPDATE game.characters SET solar_system_id=$2, station_id=NULL WHERE character_id=$1", &[&character, &system]).await.unwrap();
        created.push(next_carrier);
        selection::set_ship(&db, character, next_carrier).await.unwrap();
        assert!(inventory::move_item(&db, &saved, next_carrier, infinity_core::consts::FLAG_FIGHTER_BAY, character, false).await.unwrap());
        let row = infinity_storage::dao::items::space_ships::FreeShip { item_id: next_carrier, type_id: hull, owner_id: character, corporation_id: 1, alliance_id: -1, pos: [0.0; 3] };
        let prepared = crate::services::ship::balls::piloted(&db, sde.clone(), &row, character, 0.0).await.unwrap();
        world.with(system, move |actor| prepared.install(actor, |actor, ball| actor.add_ship(ball))).await.unwrap();
        let next_identity = Identity { ship_id: Some(next_carrier), ..identity };
        let reloaded = crate::services::fighters::load(&next_identity, &db, &world, &sde, squadron, 159, fighter_policy.clone()).await.unwrap();
        assert_eq!((reloaded.squadron, reloaded.quantity), (squadron, 1));
        assert_eq!(infinity_storage::dao::fighters::members::list(&db, squadron, 1).await.unwrap(), survivors);
        assert_eq!(infinity_storage::dao::fighters::abilities::member_states(&db, squadron, 1).await.unwrap(), survivor_slots);
        crate::scheduler::cancel(&db, &crate::services::fighters::lifecycle::job_id(next_carrier, 159)).await.unwrap();
        for member in member_before.iter().skip(1).chain(&doomed_before) {
            assert!(infinity_storage::dao::fighters::losses::settled(&db, member.squadron_id, 1, member.member_incarnation).await.unwrap());
        }
        world.remove_ball(system, next_carrier).await;
        assert!(db.query_opt("SELECT 1 FROM game.killmails WHERE victim_id=$1 AND victim_item_id=$2", &[&character, &root]).await.unwrap().is_some());
    }).await;
    world.fighters_drain().await;
    world.unregister_pilot_generation(character, Some(1));
    db.execute("DELETE FROM game.fighter_member_losses WHERE squadron_id=ANY($1)", &[&created]).await.unwrap();
    for id in &created {
        for flag in [159, 160, 161] {
            crate::scheduler::cancel(&db, &crate::services::fighters::lifecycle::job_id(*id, flag)).await.unwrap();
        }
    }
    infinity_storage::dao::items::fighters::clear_tubes(&db, &created).await.unwrap();
    remove_tree(&db, &created).await;
    scrub_fixture_extras(&db, fixture).await;
    cleanup(&db, fixture, &created).await;
    resume_scenario(result);
}
