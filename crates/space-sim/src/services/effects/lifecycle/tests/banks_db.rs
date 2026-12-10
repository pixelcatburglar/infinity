//! Real actor regression: activating a bank by a slave and offlining a member.
use super::*;
use crate::services::effects::online::set_online;
use infinity_core::{
    consts::{dogma::ATTR_CAPACITOR_CAPACITY, dogma::ATTR_RECHARGE_RATE, dogma::ATTR_SCAN_RESOLUTION, CATEGORY_CHARGE, CATEGORY_MODULE, CATEGORY_SHIP, FLAG_HI_SLOT_FIRST, GROUPABLE_GROUP_IDS},
};
use {crate::{client::Client, services::{combat::{self, targeting_charges::loaded}, effects::registry::EffectAttribute}, space::{Ball, WarpState, World, MODE_STOP}}, infinity_storage::dao::items::{charges, combat as item_combat, dogma}}; use infinity_service::call::{Call, CallResult};

/// Client dogma.const.attributeMaxGroupActive.
const MAX_GROUP_ACTIVE: i32 = 763;

fn ball(id: i64, type_id: i32, owner: i64, pilot: Option<i64>) -> Ball {
    Ball { id, type_id, owner_id: owner, corp_id: 1, alliance_id: -1, char_id: pilot,
        signature_radius: None, mode: MODE_STOP, radius: 100.0, mass: 1e6, max_vel: 0.0,
        agility: 1.0, speed_fraction: 0.0, pos: [0.0; 3], vel: [0.0; 3], old_pos: [0.0; 3],
        old_vel: [0.0; 3], segment_acceleration: None, goto: [0.0; 3], follow_id: 0,
        follow_range: 0.0, free: false, global: false, massive: false, interactive: false,
        warp: WarpState::default(), last_ms: 0, interpolation_anchor_ms: 0,
        effect_stamp: 0, cloak: 0, cloak_until: 0, health: [1.0; 3], launcher: 0, slim: Vec::new() }
}

async fn call(client: &mut Client, method: &str, args: &[Value]) -> CallResult {
    let kwargs = Value::Dict(vec![]);
    let call = Call { request: None, service: "dogmaIM", method, args, kwargs: &kwargs, bound: false, bind_params: None };
    crate::services::dogma::dispatch(client, &call).await
}
#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL with SDE"]
async fn slave_activation_fires_bank_and_offline_stops_actor_cycle() {
    run_bank(None).await;
}
#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL with SDE; run serially"]
async fn single_and_banked_repeats_use_resident_inputs() {
    run_bank(Some(1)).await;
    run_bank(Some(3)).await;
}

async fn run_bank(scheduled: Option<usize>) {
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = Arc::new(crate::sde::load(&db).await.unwrap());
    let size = sde.dogma.attributes_by_name("chargeSize").next().map(|a| a.attribute_id);
    let (gun, ammo, effect_name, effect_id, duration_attr) = sde.types.iter()
        .filter(|m| m.published == Some(true) && m.category_id == Some(CATEGORY_MODULE)
            && m.group_id.is_some_and(|g| GROUPABLE_GROUP_IDS.contains(&i64::from(g))))
        .filter(|m| m.effects().iter().any(|e| i64::from(e.effect_id) == infinity_core::consts::dogma::EFFECT_ONLINE))
        .find_map(|m| {
            let effect = m.effects().iter().find_map(|e| {
                let effect = registry::resolve(&sde, e.effect_id)?;
                let row = sde.dogma.effect(e.effect_id)?;
                let name = row.name.as_ref()?;
                (effect.kind == EffectKind::Turret && effect.guid.as_deref().is_some_and(|guid| !guid.is_empty())
                    && sde.dogma.effects_by_name(name).count() == 1)
                    .then_some((effect, name.clone()))
            })?;
            let groups: Vec<_> = ["chargeGroup1", "chargeGroup2", "chargeGroup3", "chargeGroup4", "chargeGroup5"].iter()
                .flat_map(|name| sde.dogma.attributes_by_name(name)).filter_map(|a| m.attribute(a.attribute_id)).collect();
            let module_size = size.and_then(|id| m.attribute(id));
            let capacity = m.capacity.or_else(|| m.attribute(infinity_core::consts::dogma::ATTR_CAPACITY))?;
            let c = sde.types.iter().find(|c| c.published == Some(true) && c.category_id == Some(CATEGORY_CHARGE)
                && c.group_id.is_some_and(|g| groups.contains(&f64::from(g)))
                && (module_size.is_none_or(|v| v <= 0.0) || size.and_then(|id| c.attribute(id)) == module_size)
                && c.volume.is_some_and(|v| v.is_finite() && v > 0.0 && capacity.is_finite() && capacity >= 3.0 * v))?;
            Some((m.type_id, c.type_id, effect.1, effect.0.id, effect.0.attribute(EffectAttribute::Duration)?))
        }).expect("published groupable turret with FX and compatible ammunition");
    let ship_type = sde.types.iter().find(|t| t.published == Some(true) && t.category_id == Some(CATEGORY_SHIP)
        && t.attribute(ATTR_CAPACITOR_CAPACITY).is_some_and(|v| v.is_finite() && v > 0.0)
        && t.attribute(ATTR_RECHARGE_RATE).is_some_and(|v| v.is_finite() && v > 0.0)
        && t.attribute(ATTR_SCAN_RESOLUTION).is_some_and(|v| v.is_finite() && v > 0.0)).unwrap().type_id;
    let account: i64 = db.query_one("INSERT INTO game.accounts (user_name,password_hash,role) VALUES ('bank-smoke-' || nextval('game.accounts_user_id_seq')::text,$1,0) RETURNING user_id", &[&&b"fixture"[..]]).await.unwrap().get("user_id");
    let character: i64 = db.query_one("INSERT INTO game.characters (user_id,name,race_id,bloodline_id,gender_id,corporation_id) VALUES ($1,'bank-smoke-' || nextval('game.characters_character_id_seq')::text,1,1,1,1) RETURNING character_id", &[&account]).await.unwrap().get("character_id");
    for (skill, level) in infinity_social::skills::requirements::requirements(&sde, gun) {
        let rank = sde.types.get(skill)
            .and_then(|t| t.fit_attribute(infinity_core::consts::dogma::ATTR_SKILL_TIME_CONSTANT))
            .filter(|rank| rank.is_finite() && *rank > 0.0)
            .expect("module prerequisite rank");
        let points = infinity_social::skills::formulas::sp_for_level(rank, i64::from(level));
        db.execute("INSERT INTO game.skills (character_id,type_id,level,skill_points) VALUES ($1,$2,$3,$4) ON CONFLICT (character_id,type_id) DO UPDATE SET level=GREATEST(game.skills.level,EXCLUDED.level),skill_points=GREATEST(game.skills.skill_points,EXCLUDED.skill_points)", &[&character, &skill, &level, &points]).await.unwrap();
    }
    let ship: i64 = db.query_one("INSERT INTO game.items (type_id,owner_id,location_id,flag_id,quantity,singleton,x,y,z) VALUES ($1,$2,1,0,1,true,0,0,0) RETURNING item_id", &[&ship_type,&character]).await.unwrap().get("item_id");
    let target: i64 = db.query_one("INSERT INTO game.items (type_id,owner_id,location_id,flag_id,quantity,singleton,x,y,z) VALUES ($1,$2,1,0,1,true,0,0,0) RETURNING item_id", &[&ship_type,&character]).await.unwrap().get("item_id");
    let mut guns = Vec::new();
    for i in 0..scheduled.unwrap_or(4) {
        let flag = FLAG_HI_SLOT_FIRST + i as i32;
        let owner = if i == 3 { ship } else { character };
        let id: i64 = db.query_one("INSERT INTO game.items (type_id,owner_id,location_id,flag_id,quantity,singleton,online) VALUES ($1,$2,$3,$4,1,true,true) RETURNING item_id", &[&gun,&owner,&ship,&flag]).await.unwrap().get("item_id");
        guns.push(id);
        if i < 3 { db.execute("INSERT INTO game.module_charges (ship_id,flag_id,type_id,quantity) VALUES ($1,$2,$3,$4)", &[&ship, &flag, &ammo, &(if scheduled.is_some() { 2_i64 } else { 3_i64 })]).await.unwrap(); }
    }
    // A long real cycle leaves enough time to observe the first volley and stop it.
    dogma::set_override(&db, guns[0], duration_attr, 30_000.0).await.unwrap();
    dogma::set_override(&db, ship, ATTR_CAPACITOR_CAPACITY, 1_000_000.0).await.unwrap();
    dogma::set_override(&db, ship, infinity_core::consts::dogma::ATTR_CPU_OUTPUT, 1_000_000.0).await.unwrap();
    dogma::set_override(&db, ship, infinity_core::consts::dogma::ATTR_POWER_OUTPUT, 1_000_000.0).await.unwrap();
    if scheduled != Some(1) {
        item_combat::move_bank(&db, ship, guns[0], guns[1]).await.unwrap();
        item_combat::move_bank(&db, ship, guns[0], guns[2]).await.unwrap();
    }
    if scheduled.is_some() {
        for &module in &guns {
            for (attribute, value) in [(infinity_core::consts::dogma::ATTR_DAMAGE_MULTIPLIER, 1.0),
                (infinity_core::consts::dogma::ATTR_TRACKING_SPEED, 1e9),
                (infinity_core::consts::dogma::ATTR_MAX_RANGE, 1e9)] {
                dogma::set_override(&db, module, attribute, value).await.unwrap();
            }
        }
        for attribute in [infinity_core::consts::dogma::ATTR_SHIELD_CAPACITY,
            infinity_core::consts::dogma::ATTR_ARMOR_HP, infinity_core::consts::dogma::ATTR_STRUCTURE_HP] {
            dogma::set_override(&db, target, attribute, 1e12).await.unwrap();
        }
    }
    let world = World::new(db.clone(), sde.clone(), 1);
    crate::services::crimewatch::safety::prime(&db, character).await.expect("confirm pilot safety");
    let w = world.clone();
    let d = db.clone();
    let ids = guns.clone();
    let result = tokio::spawn(async move {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let _peer = tokio::net::TcpStream::connect(listener.local_addr().unwrap()).await.unwrap();
        let (stream, address) = listener.accept().await.unwrap();
        let mut client = Client::new(infinity_wire::conn::Conn::new(stream, address), Arc::new(infinity_config::Config::default()), d.clone(), sde,
            crate::chat::Hub::new("localhost", d.clone(), w.clone()), w.clone(), crate::handshake::Login { user_id: account, user_name: "bank-smoke".into(), role: 0, client_id: 1, session_id: 1, language_id: "EN".into() });
        client.session.apply(vec![("charid", Value::Int(character)), ("shipid", Value::Int(ship)), ("solarsystemid", Value::Int(1))]);
        let (notify, mut notifications) = tokio::sync::mpsc::unbounded_channel();
        client.notify_tx = notify.clone();
        w.register_pilot(character, notify);
        w.system(1).await.unwrap();
        let market = infinity_economy::market::lock().await;
        let hull = infinity_storage::dao::items::space_ships::FreeShip { item_id: ship, type_id: ship_type, owner_id: character, corporation_id: 1, alliance_id: -1, pos: [0.0; 3] };
        let prepared = crate::services::ship::balls::piloted(&d, w.sde().clone(), &hull, character, 0.0).await.ok().expect("prepare fitted ship");
        w.with(1, move |s| prepared.install(s, |s, ball| s.add_ship(ball))).await.unwrap();
        drop(market);
        crate::services::effects::tests::fixture::admit(&d, &w, 1, ball(target, ship_type, character, None)).await;
        crate::services::tests::fixture::bind_cold(&w, 1, ship_type, &[(character, ship), (character, target)]).await;
        let (destiny, mut events) = tokio::sync::mpsc::unbounded_channel();
        w.observe(1, character, ship, destiny).await.unwrap();
        call(&mut client, "AddTarget", &[Value::Int(target)]).await.ok().expect("target request");
        tokio::time::timeout(std::time::Duration::from_secs(90), async {
            while !combat::targeting_charges::targets_of(character).contains(&target) { assert!(w.after(1, 200).await); }
        }).await.expect("target lock");
        if let Some(count) = scheduled {
            let args = [Value::Int(ids[0]), Value::str(&effect_name), Value::Int(target), Value::Int(2)];
            call(&mut client, "Activate", &args).await.expect("activate scheduled weapon");
            let mut damage = [Vec::new(), Vec::new()];
            for ordinal in 0..2 {
                let mut changed = std::collections::HashSet::new();
                let mut hits = 0;
                tokio::time::timeout(std::time::Duration::from_secs(90), async {
                    while changed.len() < count || hits == 0 {
                        let (name, args) = notifications.recv().await.expect("weapon notifications");
                        if name == "OnModuleAttributeChanges" {
                            let [Value::List(rows)] = args.as_slice() else { continue };
                            for row in rows {
                                let Value::Tuple(fields) = row else { continue };
                                if fields.get(3).and_then(Value::as_int) != Some(i64::from(infinity_core::consts::dogma::ATTR_QUANTITY)) { continue; }
                                let Some(Value::Tuple(key)) = fields.get(2) else { continue };
                                if key.first().and_then(Value::as_int) != Some(ship) { continue; }
                                let Some(flag) = key.get(1).and_then(Value::as_int) else { continue };
                                if (i64::from(FLAG_HI_SLOT_FIRST)..i64::from(FLAG_HI_SLOT_FIRST) + count as i64).contains(&flag) {
                                    assert_eq!(fields[5], Value::Int(1 - ordinal as i64));
                                    assert_eq!(fields[6], Value::Int(2 - ordinal as i64));
                                    assert!(changed.insert(flag), "member consumed twice");
                                }
                            }
                        }
                        if name == "OnDamageMessage" {
                            if let Some(payload) = args.first().filter(|payload| payload.get("target") == Some(&Value::Int(target))) {
                                let Some(Value::Float(amount)) = payload.get("damage") else { panic!("damage amount") };
                                assert!(*amount > 0.0);
                                assert_eq!(payload.get("isBanked"), Some(&Value::Bool(count > 1)), "volley report banking");
                                damage[ordinal].push(*amount);
                                hits += 1;
                            }
                        }
                    }
                }).await.expect("scheduled volley did not finish");
                assert_eq!(hits, 1, "one report per volley");
                eprintln!("weapon members={count} completed-volley={}", ordinal + 1);
                let members = ids.clone();
                let remaining = w.with(1, move |s| s.with_combat_fit(ship, |fit, _, _|
                    members.iter().map(|&module| fit.dogma.source_type(Key::Charge(module))).collect::<Vec<_>>())).await.flatten().unwrap();
                assert_eq!(remaining, vec![(ordinal == 0).then_some(ammo); count]);
                if ordinal == 0 {
                    for &module in &ids {
                        crate::services::effects::tests::fixture::gm_value(&mut client, module,
                            infinity_core::consts::dogma::ATTR_DAMAGE_MULTIPLIER, 100.0).await;
                    }
                }
            }
            assert!(damage[1].iter().all(|amount| *amount > 10.0 * damage[0].iter().copied().fold(0.0, f64::max)), "a member kept old captured damage");
            w.flush_positions().await.unwrap();
            for i in 0..count { assert_eq!(loaded(&d, ship, FLAG_HI_SLOT_FIRST + i as i32).await.unwrap(), None); }
            while let Ok((name, args)) = notifications.try_recv() {
                assert!(name != "OnDamageMessage" || args.first().and_then(|p| p.get("target")) != Some(&Value::Int(target)), "extra volley report");
            }
            combat::reset(&client);
            w.unobserve(character);
            return;
        }
        // An unauthorized original slave may not inherit the owned master's authority.
        item_combat::move_bank(&d, ship, ids[0], ids[3]).await.unwrap();
        let fit = crate::services::fit::Fit::load_in_space(&d, &w, 1, character, ship).await.expect("load bank identities");
        assert!(crate::services::tests::fixture::publish_fitting(&w, 1, character, ship, fit).await, "publish bank identities");
        let args = |item| vec![Value::Int(item), Value::str(&effect_name), Value::Int(target), Value::Int(20)];
        assert!(matches!(call(&mut client, "Activate", &args(ids[3])).await,
            Err(infinity_service::call::CallError::User { msg, dict })
                if msg == infinity_core::messages::MSG_CUSTOM_NOTIFY && dict.iter().any(|(key, value)|
                    key == "notify" && *value == Value::unicode(infinity_core::messages::ITEM_NOT_AT_ORIGINAL_LOCATION))));
        assert!(matches!(call(&mut client, "Activate", &args(ids[0])).await,
            Err(infinity_service::call::CallError::User { msg, dict })
                if msg == infinity_core::messages::MSG_CUSTOM_NOTIFY && dict.iter().any(|(key, value)|
                    key == "notify" && *value == Value::unicode(infinity_core::messages::ITEM_NOT_AT_ORIGINAL_LOCATION))));
        { let st = state(); assert!(!st.active.contains_key(&ids[0]) && !st.active.contains_key(&ids[3])); }
        d.execute("DELETE FROM game.weapon_banks WHERE ship_id=$1 AND slave_id=$2", &[&ship,&ids[3]]).await.unwrap();
        // The foreign module was deliberately invalid; remove it from both the database fit and resident fit.
        assert_eq!(d.execute("UPDATE game.items SET location_id=$2, flag_id=$3, online=false WHERE item_id=$1 AND owner_id=$2 AND location_id=$2", &[&ids[3], &ship, &infinity_core::consts::FLAG_HANGAR]).await.unwrap(), 1);
        let fit = crate::services::fit::Fit::load_in_space(&d, &w, 1, character, ship).await.expect("load isolated fit");
        assert!(crate::services::tests::fixture::publish_fitting(&w, 1, character, ship, fit).await, "publish isolated fit");
        for &id in &ids[..3] { dogma::set_override(&d, id, MAX_GROUP_ACTIVE, 2.0).await.unwrap(); }
        let fit = crate::services::fit::Fit::load_in_space(&d, &w, 1, character, ship).await.expect("load activation limit");
        assert!(crate::services::tests::fixture::publish_fitting(&w, 1, character, ship, fit).await, "publish activation limit");
        match call(&mut client, "Activate", &args(ids[1])).await {
            Err(infinity_service::call::CallError::User { msg, dict }) => {
                assert_eq!(msg, infinity_core::messages::MSG_EFFECT_CROWDED_OUT);
                assert!(dict.iter().any(|(key, value)| key == "module" && *value == Value::Int(i64::from(gun))));
                assert!(dict.iter().any(|(key, value)| key == "count" && *value == Value::Int(2)));
            }
            _ => panic!("expected EffectCrowdedOut"),
        }
        {
            let st = state();
            for id in &ids[..3] {
                assert!(!st.active.contains_key(id));
                assert!(!st.activation_generation.contains_key(id));
            }
        }
        assert!(w.after(1, 200).await);
        while let Ok((name, payload)) = notifications.try_recv() {
            assert!(name != "OnGodmaShipEffect" || payload.get(1).and_then(Value::as_int) != Some(effect_id)
                || payload.get(3).and_then(Value::as_int) != Some(1)
                || !payload.first().and_then(Value::as_int).is_some_and(|id| ids[..3].contains(&id)));
        }
        while let Ok(delivery) = events.try_recv() {
            let batch = match delivery {
                crate::space::SceneDelivery::Destiny(batch) => batch,
                crate::space::SceneDelivery::Notify { event, .. } => { assert_eq!(event, "OnFleetStateChange"); continue; }
            };
            for event in &batch.events() {
                let Value::Tuple(envelope) = event else { continue };
                let Some(Value::Tuple(call)) = envelope.get(1) else { continue };
                if call.first() != Some(&Value::str("OnSpecialFX")) { continue; }
                let Some(Value::Tuple(args)) = call.get(1) else { continue };
                assert!(args.get(7).and_then(Value::as_int) != Some(1)
                    || !args.get(1).and_then(Value::as_int).is_some_and(|id| ids[..3].contains(&id)));
            }
        }
        for &id in &ids[..3] { dogma::clear_override(&d, id, MAX_GROUP_ACTIVE).await.unwrap(); }
        let fit = crate::services::fit::Fit::load_in_space(&d, &w, 1, character, ship).await.expect("load cleared activation limit");
        assert!(crate::services::tests::fixture::publish_fitting(&w, 1, character, ship, fit).await, "publish cleared activation limit");
        call(&mut client, "Activate", &args(ids[1])).await.expect("activate slave");
        let stop = { let st = state();
            assert!(!st.active.contains_key(&ids[1]) && !st.active.contains_key(&ids[2]));
            st.active.get(&ids[0]).expect("master active").stop.clone()
        };
        let mut start_notifications = 0;
        while let Ok((name, payload)) = notifications.try_recv() {
            if name == "OnGodmaShipEffect" && payload.get(1).and_then(Value::as_int) == Some(effect_id) && payload.get(3).and_then(Value::as_int) == Some(1) {
                assert_eq!(payload[0], Value::Int(ids[0])); start_notifications += 1;
            }
        }
        assert_eq!(start_notifications, 1);
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            loop {
                let mut ready = true;
                for i in 0..3 {
                    let module = ids[i];
                    ready &= w.with(1, move |s| s.loaded_effective(ship, module)).await.flatten().map(|v| (v.1, v.2)) == Some((ammo, 2));
                }
                if ready { break; }
                assert!(w.after(1, 100).await);
            }
        }).await.expect("first bank volley");
        let mut seen = std::collections::HashSet::new();
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while seen.len() < 3 {
                let batch = match events.recv().await.expect("destiny observer") {
                    crate::space::SceneDelivery::Destiny(batch) => batch,
                    crate::space::SceneDelivery::Notify { event, .. } => { assert_eq!(event, "OnFleetStateChange"); continue; }
                };
                for event in &batch.events() {
                    let Value::Tuple(envelope) = event else { continue };
                    let Some(Value::Tuple(call)) = envelope.get(1) else { continue };
                    if call.first() != Some(&Value::str("OnSpecialFX")) { continue; }
                    let Some(Value::Tuple(args)) = call.get(1) else { continue };
                    if args.get(7).and_then(Value::as_int) == Some(1) {
                        if let Some(id) = args.get(1).and_then(Value::as_int) { if ids[..3].contains(&id) { seen.insert(id); } }
                    }
                }
            }
        }).await.expect("per-gun firing FX");
        set_online(&infinity_service::identity::Identity::from_session(&client.session), &client.db, &client.world, &client.sde, client.notify_tx.clone(), client.login.user_id, ship, ids[1], false, |notification| super::super::super::online::dispatch_notification(notification, &client.world, &client.notify_tx, client.session.int("charid"))).await.expect("offline slave");
        assert!(charges::banks(&d, ship).await.unwrap().is_empty());
        assert!(stop.load(Ordering::Relaxed));
        tokio::time::timeout(std::time::Duration::from_secs(40), async {
            while state().active.contains_key(&ids[0]) { assert!(w.after(1, 100).await); }
        }).await.expect("master cycle retirement");
        w.flush_positions().await.unwrap();
        for i in 0..3 { assert_eq!(loaded(&d, ship, FLAG_HI_SLOT_FIRST + i).await.ok().unwrap(), Some((ammo, 2, None))); }
        // A competing forced offline commits while activation is waiting for the shared lock.
        while notifications.try_recv().is_ok() {}
        while let Ok(delivery) = events.try_recv() {
            match delivery {
                crate::space::SceneDelivery::Destiny(_) => {}
                crate::space::SceneDelivery::Notify { event, .. } => assert_eq!(event, "OnFleetStateChange"),
            }
        }
        let policy = super::super::super::online::OnlinePolicy::from_identity(&infinity_service::identity::Identity::from_session(&client.session), client.notify_tx.clone()).ok().expect("derive online policy");
        let lock = w.lock_ship(ship).await;
        let activation_args = args(ids[0]);
        let (started, waiting) = tokio::sync::oneshot::channel();
        let activation = tokio::spawn(async move {
            let _ = started.send(());
            let result = call(&mut client, "Activate", &activation_args).await;
            (client, result)
        });
        waiting.await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        let completed_before_offline = activation.is_finished();
        let master = ids[0];
        let sde = w.sde().clone();
        let fences = super::super::super::online::capture_online_fences(&w, &[character]).await;
        let fit_revision = w.with(1, move |s| s.combat_fit_revision(ship)).await.flatten().expect("cached fit");
        let dispatch_world = w.clone();
        let offline = d.transaction(
            move |tx, outbox: &mut crate::db::outbox::Outbox<super::super::super::online::OnlineChanged>| {
                let policy = policy.clone();
                let sde = sde.clone();
                let fences = fences.clone();
                Box::pin(async move {
                    let before = super::super::super::online::fitting::capture(tx, &sde, &fences, character, ship).await?;
                    let (changed, fit) = super::super::super::online::set_online_core(tx, &sde, &policy, outbox, &fences, ship, master, false).await?;
                    super::super::super::online::fitting::finish(tx, before, fit, outbox).await?;
                    Ok(changed)
                })
            },
            move |changed, outbox| async move {
                super::super::super::online::dispatch_changed_world(changed, outbox, &dispatch_world)
            },
        ).await;
        let published_revision = w.with(1, move |s| s.combat_fit_revision(ship)).await.flatten().expect("cached fit");
        drop(lock);
        let (client, activation_result) = activation.await.unwrap();
        assert!(published_revision > fit_revision, "committed offline must update the captured actor membership");
        assert!(offline.ok().expect("forced offline transaction"));
        assert!(!completed_before_offline, "activation bypassed the fitting lock");
        assert!(activation_result.is_err(), "offline module activated");
        {
            let st = state();
            for id in &ids[..3] {
                assert!(!st.active.contains_key(id));
                assert!(!st.activation_generation.contains_key(id));
            }
        }
        assert!(w.after(1, 200).await);
        while let Ok((name, payload)) = notifications.try_recv() {
            assert!(name != "OnGodmaShipEffect" || payload.get(1).and_then(Value::as_int) != Some(effect_id)
                || payload.get(3).and_then(Value::as_int) != Some(1)
                || !payload.first().and_then(Value::as_int).is_some_and(|id| ids[..3].contains(&id)));
        }
        while let Ok(delivery) = events.try_recv() {
            let batch = match delivery {
                crate::space::SceneDelivery::Destiny(batch) => batch,
                crate::space::SceneDelivery::Notify { event, .. } => { assert_eq!(event, "OnFleetStateChange"); continue; }
            };
            for event in &batch.events() {
                let Value::Tuple(envelope) = event else { continue };
                let Some(Value::Tuple(call)) = envelope.get(1) else { continue };
                if call.first() != Some(&Value::str("OnSpecialFX")) { continue; }
                let Some(Value::Tuple(args)) = call.get(1) else { continue };
                assert!(args.get(7).and_then(Value::as_int) != Some(1)
                    || !args.get(1).and_then(Value::as_int).is_some_and(|id| ids[..3].contains(&id)));
            }
        }
        combat::reset(&client);
        w.unobserve(character);
    }).await;
    {
        let mut st = state();
        for id in &guns {
            if let Some(active) = st.active.remove(id) { active.stop.store(true, Ordering::Relaxed); }
            st.activation_generation.remove(id);
        }
    }
    combat::forget_gm_spawn(&world, target);
    world.unobserve(character);
    world.remove_ball(1, ship).await;
    world.remove_ball(1, target).await;
    world.unregister_pilot_generation(character, None);
    world.flush_positions().await.unwrap();
    combat::forget_ship(ship);
    combat::forget_ship(target);
    db.transaction(|tx, _: &mut ()| Box::pin(async move {
        crate::services::tests::fixture::cleanup_progress(tx, &[account, character], &[character]).await?;
        let kills: Vec<i64> = tx.query("SELECT kill_id FROM game.killmails WHERE victim_item_id = ANY($1)", &[&&[ship, target][..]]).await?.iter().map(|row| row.get("kill_id")).collect();
        crate::services::tests::fixture::cleanup_killmail_rewards(tx, &kills).await?;
        Ok::<_, infinity_storage::Error>(())
    }), |(), ()| async move { Ok(()) }).await.unwrap();
    db.execute("DELETE FROM game.weapon_banks WHERE ship_id=$1", &[&ship]).await.unwrap();
    db.execute("DELETE FROM game.module_charges WHERE ship_id=$1", &[&ship]).await.unwrap();
    let mut items = guns; items.extend([ship, target]);
    db.execute("DELETE FROM game.item_attributes WHERE item_id = ANY($1)", &[&items]).await.unwrap();
    db.execute("DELETE FROM game.items WHERE item_id = ANY($1)", &[&items]).await.unwrap();
    db.execute("DELETE FROM game.skills WHERE character_id=$1", &[&character]).await.unwrap();
    db.execute("DELETE FROM game.characters WHERE character_id=$1", &[&character]).await.unwrap();
    db.execute("DELETE FROM game.accounts WHERE user_id=$1", &[&account]).await.unwrap();
    result.unwrap();
}
