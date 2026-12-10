//! Dedicated database regressions for committed player damage and ship loss.
use crate::services::fit::Fit;
use infinity_core::time::{filetime_now};
use super::*;
use infinity_core::{consts::{CATEGORY_MODULE, CATEGORY_SHIP, FLAG_HI_SLOT_FIRST, TYPE_CAPSULE}};
use {infinity_storage::dao::{characters, insurance, items}, crate::services::combat::damage::DamageSource};
use crate::tests::catch_scenario;
use std::future::Future;

struct Fixture {
    db: Db,
    world: Arc<World>,
    account: i64,
    owner: i64,
    attackers: [i64; 2],
    ship: i64,
    ship_type: i32,
    system: i64,
    attacker_ships: [i64; 2],
    modules: [i64; 2],
    weapon_type: i32,
    effect: i64,
    generations: [u64; 2],
    sequences: [std::sync::atomic::AtomicU64; 2],
}

impl Fixture {
    async fn new() -> Self {
        crate::tests::init_config();
        let db = Db::connect(&crate::tests::database::test_database()).await.unwrap();
        let sde = Arc::new(crate::sde::load(&db).await.unwrap());
        let policy: serde_json::Value = serde_json::from_str(include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/lua/content/auto_killmarks/data/policy.json"))).unwrap();
        let excluded = policy["excluded_victim_groups"].as_array().unwrap();
        let ship_type = sde.types.iter().find(|t| t.published == Some(true) && t.category_id == Some(CATEGORY_SHIP)
            && t.type_id != TYPE_CAPSULE && t.base_price.is_some_and(|v| v > 1.0)
            && t.group_id.is_some_and(|g| !excluded.iter().any(|id| id.as_i64() == Some(i64::from(g))) && sde.repairable_ship.enters_recovery(t.type_id, g, CATEGORY_SHIP) && !sde.repairable_ship.unrepairable(CATEGORY_SHIP, g, t.type_id))
            && [ATTR_SHIELD_CAPACITY, ATTR_ARMOR_HP, ATTR_STRUCTURE_HP, ATTR_SHIELD_RECHARGE_RATE,
                ATTR_SHIELD_EM_DAMAGE_RESONANCE, ATTR_ARMOR_EM_DAMAGE_RESONANCE, ATTR_STRUCTURE_EM_DAMAGE_RESONANCE]
                .iter().all(|&a| t.attribute(a).unwrap_or(0.0) > 0.0)).unwrap().type_id;
        let (weapon_type, effect) = sde.types.iter()
            .filter(|t| t.published == Some(true) && t.category_id == Some(CATEGORY_MODULE))
            .find_map(|t| t.effects().iter().find_map(|e| {
                crate::services::effects::registry::resolve(&sde, e.effect_id)
                    .filter(|effect| effect.kind == crate::services::effects::EffectKind::Turret)
                    .map(|effect| (t.type_id, effect.id))
            })).expect("published turret module");
        let row = sde.map.systems().find(|s| s.constellation_id.is_some() && s.region_id.is_some()).unwrap();
        let (system, constellation, region) = (row.solar_system_id, row.constellation_id.unwrap(), row.region_id.unwrap());
        let home = sde.map.stations().find(|s| s.solar_system_id.is_some() && s.constellation_id.is_some() && s.region_id.is_some()).unwrap().station_id;
        let (account, owner, attackers, ship, attacker_ships, modules) = db.transaction(|tx, _: &mut ()| Box::pin(async move {
            let account: i64 = tx.query_one("INSERT INTO game.accounts (user_name,password_hash,role) VALUES (nextval('game.accounts_user_id_seq')::text,''::bytea,0) RETURNING user_id", &[]).await?.get("user_id");
            let mut characters = Vec::new();
            for _ in 0..3 {
                characters.push(tx.query_one("INSERT INTO game.characters (user_id,name,race_id,bloodline_id,gender_id,corporation_id,station_id,solar_system_id,constellation_id,region_id,balance,home_station_id) VALUES ($1,nextval('game.characters_character_id_seq')::text,1,1,1,1,NULL,$2,$3,$4,0,$5) RETURNING character_id", &[&account, &system, &constellation, &region, &home]).await?.get::<_, i64>("character_id"));
            }
            let owner = characters[0];
            let attackers = [characters[1], characters[2]];
            let mut attacker_ships = [0; 2];
            let mut modules = [0; 2];
            for i in 0..2 {
                attacker_ships[i] = items::creation::positioned(tx, ship_type, attackers[i], system, [0.0; 3]).await?;
                items::ship_assembly::begin_new(tx, &[attacker_ships[i]]).await?;
                characters::selection::set_ship(tx, attackers[i], attacker_ships[i]).await?;
                modules[i] = items::creation::rookie_ship(tx, weapon_type, attackers[i], attacker_ships[i], FLAG_HI_SLOT_FIRST).await?;
                tx.execute("UPDATE game.items SET online=true WHERE item_id=$1", &[&modules[i]]).await?;
            }
            let ship = items::creation::positioned(tx, ship_type, owner, system, [0.0; 3]).await?;
            items::ship_assembly::begin_new(tx, &[ship]).await?;
            characters::selection::set_ship(tx, owner, ship).await?;
            Ok::<_, infinity_storage::Error>((account, owner, attackers, ship, attacker_ships, modules))
        }), |value, ()| async move { Ok(value) }).await.unwrap();
        let world = World::new(db.clone(), sde.clone(), 1);
        let fixture = Self { db, world, account, owner, attackers, ship, ship_type, system,
            attacker_ships, modules, weapon_type, effect: i64::from(effect),
            generations: [crate::space::targeting::next_generation(), crate::space::targeting::next_generation()],
            sequences: std::array::from_fn(|_| std::sync::atomic::AtomicU64::new(0)) };
        let result = catch_scenario(async {
            fixture.world.system(system).await.unwrap();
            for (item_id, pilot) in [(ship, owner), (attacker_ships[0], attackers[0]), (attacker_ships[1], attackers[1])] {
                let row = items::space_ships::FreeShip { item_id, type_id: ship_type, owner_id: pilot, corporation_id: 1, alliance_id: -1, pos: [0.0; 3] };
                let prepared = crate::services::ship::balls::piloted(&fixture.db, sde.clone(), &row, pilot, 0.0).await.ok().unwrap();
                fixture.world.with(system, move |s| prepared.install(s, |s, ball| s.add_ship(ball))).await.unwrap();
            }
        }).await;
        if let Err(panic) = result {
            fixture.cleanup().await;
            std::panic::resume_unwind(panic);
        }
        fixture
    }

    async fn corporations(&self, victim: i64, attackers: [i64; 2]) {
        let sde = self.world.sde().clone();
        for (item_id, character, corporation_id) in [(self.ship, self.owner, victim),
            (self.attacker_ships[0], self.attackers[0], attackers[0]), (self.attacker_ships[1], self.attackers[1], attackers[1])] {
            self.db.execute("UPDATE game.characters SET corporation_id=$2 WHERE character_id=$1", &[&character, &corporation_id]).await.unwrap();
            let row = items::space_ships::FreeShip { item_id, type_id: self.ship_type, owner_id: character, corporation_id, alliance_id: -1, pos: [0.0; 3] };
            let prepared = crate::services::ship::balls::piloted(&self.db, sde.clone(), &row, character, 0.0).await.unwrap();
            self.world.with(self.system, move |system| {
                system.take(item_id);
                prepared.install(system, |system, ball| system.add_ship(ball));
            }).await.unwrap();
        }
    }

    fn source(&self, index: usize) -> DamageSource {
        DamageSource { attacker_id: Some(self.attackers[index]), source_ship_id: Some(self.attacker_ships[index]),
            source_ship_type: Some(self.ship_type), weapon_type_id: Some(self.weapon_type), ..Default::default() }
    }

    async fn hit(&self, index: usize, raw: [f64; 4], allowed: bool) -> Result<Option<damage::DamageOutcome>, infinity_service::call::CallError> {
        let sequence = self.sequences[index].fetch_update(std::sync::atomic::Ordering::Relaxed,
            std::sync::atomic::Ordering::Relaxed, |n| n.checked_add(1)).expect("sequence overflow") + 1;
        let (ship, pilot, module, effect, weapon, generation, system) = (self.attacker_ships[index],
            self.attackers[index], self.modules[index], self.effect, self.weapon_type, self.generations[index], self.system);
        let weak = Arc::downgrade(&self.world);
        let attempt = self.world.with(system, move |s| {
            let facts = s.prepare_combat_source(ship, Some(module), Some(effect), Some(weapon),
                infinity_service::facts::FactOrigin::Natural, generation, sequence, 1,
                move |s| s.pilot_ball(pilot).is_some_and(|ball| ball.id == ship)).unwrap();
            crate::services::effects::space_source::PreparedCombatAttempt::new(facts, weak, system)
        }).await.unwrap();
        let mut source = self.source(index);
        source.facts = Some(attempt.facts());
        let result = damage::apply_damage_guarded(&self.db, &self.world, system, self.ship, raw, source, false, move |_| allowed).await;
        drop(attempt);
        result
    }

    async fn insured(&self) -> f64 {
        let price = self.world.sde().prices.get(self.ship_type);
        let base = self.world.sde().types.get(self.ship_type).unwrap().base_price;
        let price = price.map(|p| p.adjusted).filter(|v| *v != 0.0)
            .or_else(|| price.map(|p| p.average).filter(|v| *v != 0.0)).or(base).unwrap();
        let now = filetime_now();
        insurance::insure(&self.db, self.ship, self.owner, self.ship_type, 1.0, now, now + 3600 * FILETIME_SECOND).await.unwrap();
        infinity_economy::market::round2(price)
    }

    async fn cleanup(self) {
        crate::services::tests::fixture::cleanup_recovery(&self.db, self.owner).await.unwrap();
        if let Some(ship) = characters::selection::ship_id(&self.db, self.owner).await.unwrap() { self.world.remove_ball(self.system, ship).await; }
        self.world.remove_ball(self.system, self.ship).await;
        self.world.unregister_pilot_generation(self.owner, None);
        for i in 0..2 {
            self.world.remove_ball(self.system, self.attacker_ships[i]).await;
            self.world.unregister_pilot_generation(self.attackers[i], None);
        }
        self.db.execute("DELETE FROM game.map_events WHERE source=$1 AND source_id IN (SELECT kill_id FROM game.killmails WHERE victim_item_id=$2)", &[&(infinity_storage::dao::map_telemetry::EventSource::Killmail as i16), &self.ship]).await.unwrap();
        let characters = vec![self.owner, self.attackers[0], self.attackers[1]];
        let account = self.account;
        let subjects = [self.owner, self.attackers[0], self.attackers[1]];
        self.db.transaction(|tx, _: &mut ()| Box::pin(async move {
            crate::services::tests::fixture::cleanup_progress(tx, &[account, subjects[0], subjects[1], subjects[2]], &subjects).await
        }), |(), ()| async move { Ok(()) }).await.unwrap();
        let kills: Vec<i64> = self.db.query("SELECT kill_id FROM game.killmails WHERE victim_item_id=$1", &[&self.ship]).await.unwrap().iter().map(|row| row.get("kill_id")).collect();
        for kill in &kills {
            let job = format!("{}:{kill}", crate::services::bounty::payout::KIND);
            self.db.execute("DELETE FROM game.jobs WHERE job_id=$1", &[&job]).await.unwrap();
            self.db.execute("DELETE FROM game.bounty_payouts WHERE killmail_id=$1", &[&kill]).await.unwrap();
        }
        self.db.execute("DELETE FROM game.notifications WHERE receiver_id=ANY($1)", &[&characters]).await.unwrap();
        let messages: Vec<i64> = self.db.query("SELECT DISTINCT m.message_id FROM game.mail_messages m LEFT JOIN game.mail_status s ON s.message_id=m.message_id WHERE m.sender_id=ANY($1) OR s.char_id=ANY($1)", &[&characters]).await.unwrap().iter().map(|row| row.get("message_id")).collect();
        self.db.execute("DELETE FROM game.mail_status WHERE message_id=ANY($1)", &[&messages]).await.unwrap();
        self.db.execute("DELETE FROM game.mail_messages WHERE message_id=ANY($1)", &[&messages]).await.unwrap();
        self.db.execute("DELETE FROM game.insurance WHERE ship_id=$1", &[&self.ship]).await.unwrap();
        self.db.execute("DELETE FROM game.killmails WHERE victim_item_id=$1", &[&self.ship]).await.unwrap();
        self.db.execute("UPDATE game.characters SET ship_id=NULL WHERE character_id=ANY($1)", &[&characters]).await.unwrap();
        self.db.execute("DELETE FROM game.items WHERE owner_id=ANY($1)", &[&characters]).await.unwrap();
        for id in [self.owner, self.attackers[0], self.attackers[1]] { self.db.execute("DELETE FROM game.characters WHERE character_id=$1", &[&id]).await.unwrap(); }
        self.db.execute("DELETE FROM game.accounts WHERE user_id=$1", &[&self.account]).await.unwrap();
    }
}

async fn assert_loss(f: &Fixture, payout: f64, winner: &damage::DamageOutcome, source: &damage::DamageSource) {
    assert_eq!(crate::db::outbox::tests::events(&f.db, "ShipLost", f.owner).await,
        vec![crate::lua::events::GameEvent::ShipLost { char_id: f.owner, ship_id: f.ship, type_id: f.ship_type, system_id: f.system }]);
    let journal = f.db.query("SELECT source_namespace,source_key FROM game.progress_events WHERE kind=$1 AND subject_character_id=$2", &[&"ShipLost", &f.owner]).await.unwrap();
    assert_eq!(journal.len(), 1);
    assert_eq!(journal[0].get::<_, String>("source_namespace"), "business");
    assert_eq!(journal[0].get::<_, String>("source_key"), format!("ShipLost:{}", f.ship));
    let groups = infinity_storage::dao::repairable_ship::list_owned(&f.db, f.owner).await.unwrap();
    assert_eq!(groups.len(), 1);
    let group = &groups[0];
    assert_eq!((group.group.kind, group.group.shape.item.get(), group.group.loss_id), (infinity_storage::dao::repairable_ship::SourceKind::PilotedShip, f.ship, Some(f.ship)));
    assert_eq!(group.items.len(), 1);
    assert_eq!(group.items[0].item.get(), f.ship);
    let custody = infinity_storage::dao::items::repairable_ship::capture_many(&f.db, &[group.items[0].item]).await.unwrap();
    assert_eq!((custody.len(), custody[0].owner, custody[0].location), (1, infinity_core::consts::NPC_CORP_INTERBUS, group.group.id.get()));
    assert!(f.db.query_opt("SELECT job_id FROM game.jobs WHERE job_id=$1", &[&format!("{}:{}", crate::services::repairable_ship::deadlines::PAYMENT, group.items[0].id.get())]).await.unwrap().is_some());
    let capsule = characters::selection::ship_id(&f.db, f.owner).await.unwrap().unwrap();
    assert_ne!(capsule, f.ship);
    assert_eq!(f.db.query("SELECT item_id FROM game.items WHERE owner_id=$1 AND type_id=$2", &[&f.owner, &TYPE_CAPSULE]).await.unwrap().len(), 1);
    assert!(insurance::contract(&f.db, f.ship).await.unwrap().is_none());
    assert_eq!(infinity_economy::wallets::balance(&f.db, f.owner).await.ok().unwrap(), infinity_core::isk::IskAmount::from_isk(payout).unwrap());
    let rows = f.db.query("SELECT final_char_id,final_ship_type,final_weapon_type,final_damage,damage_taken FROM game.killmails WHERE victim_item_id=$1", &[&f.ship]).await.unwrap();
    assert_eq!(rows.len(), 1);
    let row = &rows[0];
    assert_eq!(row.get::<_, Option<i64>>("final_char_id"), source.attacker_id);
    assert_eq!(row.get::<_, i32>("final_ship_type"), source.source_ship_type.unwrap());
    assert_eq!(row.get::<_, i32>("final_weapon_type"), source.weapon_type_id.unwrap());
    assert_eq!(row.get::<_, f64>("final_damage"), winner.dealt);
    assert_eq!(row.get::<_, f64>("damage_taken"), winner.dealt);
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run this exact test in its own process"]
async fn admitted_final_blow_awards_original_hull_not_assist_or_same_corporation() {
    let f = Fixture::new().await;
    let root = std::env::temp_dir().join(format!("killmark-award-{}", crate::handshake::random_u64()));
    let result = catch_scenario(async {
        let corps: Vec<_> = f.world.sde().npc_corporations.iter().filter(|corp| corp.corporation_id > 0).take(2).map(|corp| corp.corporation_id).collect();
        assert_eq!(corps.len(), 2);
        assert!(f.attacker_ships.iter().all(|ship| *ship < f.ship));
        f.corporations(corps[0], [corps[1], corps[1]]).await;
        crate::services::tests::fixture::start_killmark_host(&root, &f.db, f.world.sde(), &f.world).await;
        let source_ship = f.attacker_ships[1];
        let before = f.world.ball(f.system, source_ship).await.unwrap();
        let dirt = before.slim.iter().find(|(key, _)| *key == "dirtTime").map(|(_, value)| value.clone());
        assert_eq!(before.slim.iter().find(|(key, _)| *key == "kills").and_then(|(_, value)| value.as_int()), Some(0));
        let (destiny, mut events) = tokio::sync::mpsc::unbounded_channel();
        f.world.observe(f.system, f.attackers[1], source_ship, destiny).await.unwrap();
        while events.try_recv().is_ok() {}
        assert!(f.hit(0, [1.0, 0.0, 0.0, 0.0], true).await.unwrap().unwrap().dealt > 0.0);
        assert!(f.hit(1, [1e30; 4], true).await.unwrap().unwrap().lethal);
        let ball = f.world.ball(f.system, source_ship).await.unwrap();
        assert_eq!(ball.slim.iter().find(|(key, _)| *key == "kills").and_then(|(_, value)| value.as_int()), Some(1));
        assert_eq!(ball.slim.iter().find(|(key, _)| *key == "dirtTime").map(|(_, value)| value.clone()), dirt);
        let mut changes = Vec::new();
        while let Ok(delivery) = events.try_recv() {
            if let crate::space::SceneDelivery::Destiny(batch) = delivery {
                changes.extend(batch.events().iter().filter(|event| event.items().and_then(|p| p.get(1)).and_then(marshal::Value::items)
                    .is_some_and(|call| call.first().and_then(marshal::Value::as_text).is_some_and(|name| name == "OnSlimItemChange")
                        && call.get(1).and_then(marshal::Value::items).and_then(|args| args.first()).and_then(marshal::Value::as_int) == Some(source_ship))).cloned());
            }
        }
        assert_eq!(changes.len(), 1);
        let args = changes[0].items().unwrap()[1].items().unwrap()[1].items().unwrap();
        let marshal::Value::Instance(_, fields) = &args[1] else { panic!("expected slim item") };
        assert_eq!(fields.get("kills").and_then(marshal::Value::as_int), Some(1));
        assert_eq!(fields.get("dirtTime"), dirt.as_ref());
        assert_eq!(infinity_storage::dao::items::ship_appearance::load(&f.db, f.attacker_ships[0]).await.unwrap().unwrap().player_kills, 0);
        assert_eq!(infinity_storage::dao::items::ship_appearance::load(&f.db, f.attacker_ships[1]).await.unwrap().unwrap().player_kills, 1);
        assert_eq!(crate::db::outbox::tests::events(&f.db, "LossSettled", f.owner).await.len(), 1);
    }).await;
    f.world.unobserve(f.attackers[1]);
    let _ = std::fs::remove_dir_all(&root);
    f.cleanup().await;
    if let Err(panic) = result { std::panic::resume_unwind(panic); }
    let same = Fixture::new().await;
    let result = catch_scenario(async {
        let corporation = same.world.sde().npc_corporations.iter().find(|corp| corp.corporation_id > 0).unwrap().corporation_id;
        same.corporations(corporation, [corporation, corporation]).await;
        assert!(same.hit(0, [1e30; 4], true).await.unwrap().unwrap().lethal);
        assert_eq!(infinity_storage::dao::items::ship_appearance::load(&same.db, same.attacker_ships[0]).await.unwrap().unwrap().player_kills, 0);
        assert_eq!(crate::db::outbox::tests::events(&same.db, "LossSettled", same.owner).await.len(), 1);
    }).await;
    same.cleanup().await;
    if let Err(panic) = result { std::panic::resume_unwind(panic); }
    let race = Fixture::new().await;
    let result = catch_scenario(async {
        let corps: Vec<_> = race.world.sde().npc_corporations.iter().filter(|corp| corp.corporation_id > 0).take(2).map(|corp| corp.corporation_id).collect();
        race.corporations(corps[0], [corps[1], corps[1]]).await;
        let replacement = race.world.sde().types.iter().find(|ty| ty.category_id == Some(CATEGORY_SHIP) && ty.type_id != race.ship_type).unwrap().type_id;
        let config = crate::tests::database::test_database().to_pg_config().unwrap();
        let (mut client, connection) = config.connect(tokio_postgres::NoTls).await.unwrap();
        tokio::spawn(async move { connection.await.unwrap(); });
        let holder = client.transaction().await.unwrap();
        holder.execute("UPDATE game.items SET type_id=$2 WHERE item_id=$1", &[&race.attacker_ships[0], &replacement]).await.unwrap();
        let blocker = crate::dao::items::parent_locks::tests::backend_pid(&holder).await;
        let (outcome, ()) = tokio::join!(race.hit(0, [1e30; 4], true), async {
            crate::dao::items::parent_locks::tests::wait_blocked(&race.db, blocker).await;
            holder.commit().await.unwrap();
        });
        assert!(outcome.unwrap().unwrap().lethal);
        assert!(race.db.query_opt("SELECT 1 FROM game.ship_kill_counts WHERE ship_item_id=$1", &[&race.attacker_ships[0]]).await.unwrap().is_none());
        assert_eq!(crate::db::outbox::tests::events(&race.db, "LossSettled", race.owner).await.len(), 1);
    }).await;
    race.cleanup().await;
    if let Err(panic) = result { std::panic::resume_unwind(panic); }
    let retry = Fixture::new().await;
    let trigger = format!("killmark_retry_{}", retry.ship);
    let sequence = format!("game.{trigger}_seq");
    let function = format!("game.{trigger}_fn");
    let result = catch_scenario(async {
        let corps: Vec<_> = retry.world.sde().npc_corporations.iter().filter(|corp| corp.corporation_id > 0).take(2).map(|corp| corp.corporation_id).collect();
        retry.corporations(corps[0], [corps[1], corps[1]]).await;
        retry.db.execute(&format!("CREATE SEQUENCE {sequence}"), &[]).await.unwrap();
        retry.db.execute(&format!("CREATE FUNCTION {function}() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN IF NEW.ship_item_id={} AND nextval('{sequence}')=1 THEN RAISE EXCEPTION 'retry' USING ERRCODE='40001'; END IF; RETURN NEW; END $$", retry.attacker_ships[0]), &[]).await.unwrap();
        retry.db.execute(&format!("CREATE TRIGGER {trigger} AFTER INSERT ON game.ship_kill_counts FOR EACH ROW EXECUTE FUNCTION {function}()"), &[]).await.unwrap();
        assert!(retry.hit(0, [1e30; 4], true).await.unwrap().unwrap().lethal);
        assert_eq!(retry.db.query_one(&format!("SELECT last_value FROM {sequence}"), &[]).await.unwrap().get::<_, i64>("last_value"), 2);
        assert_eq!(infinity_storage::dao::items::ship_appearance::load(&retry.db, retry.attacker_ships[0]).await.unwrap().unwrap().player_kills, 1);
        assert_eq!(crate::db::outbox::tests::events(&retry.db, "LossSettled", retry.owner).await.len(), 1);
    }).await;
    retry.db.execute(&format!("DROP TRIGGER IF EXISTS {trigger} ON game.ship_kill_counts"), &[]).await.unwrap();
    retry.db.execute(&format!("DROP FUNCTION IF EXISTS {function}()"), &[]).await.unwrap();
    retry.db.execute(&format!("DROP SEQUENCE IF EXISTS {sequence}"), &[]).await.unwrap();
    retry.cleanup().await;
    if let Err(panic) = result { std::panic::resume_unwind(panic); }
    let maximum = Fixture::new().await;
    let result = catch_scenario(async {
        let corps: Vec<_> = maximum.world.sde().npc_corporations.iter().filter(|corp| corp.corporation_id > 0).take(2).map(|corp| corp.corporation_id).collect();
        maximum.corporations(corps[0], [corps[1], corps[1]]).await;
        crate::services::ship::appearance::gm::change(&maximum.db, &maximum.world, maximum.world.sde(), infinity_core::consts::GM_ROLES,
            crate::services::ship::appearance::gm::Target::Item(maximum.attacker_ships[0]), crate::services::ship::appearance::gm::Change::Kills(i64::MAX)).await.unwrap();
        assert!(maximum.hit(0, [1e30; 4], true).await.unwrap().unwrap().lethal);
        assert_eq!(infinity_storage::dao::items::ship_appearance::load(&maximum.db, maximum.attacker_ships[0]).await.unwrap().unwrap().player_kills, i64::MAX);
        assert!(infinity_storage::dao::killmails::victim_exists(&maximum.db, maximum.ship).await.unwrap());
        assert_ne!(characters::selection::ship_id(&maximum.db, maximum.owner).await.unwrap(), Some(maximum.ship));
        assert_eq!(crate::db::outbox::tests::events(&maximum.db, "LossSettled", maximum.owner).await.len(), 1);
    }).await;
    maximum.cleanup().await;
    if let Err(panic) = result { std::panic::resume_unwind(panic); }
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run this exact test in its own process"]
async fn unavailable_host_preserves_valid_loss_without_award() { unavailable_loss(false).await; }

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run this exact test in its own process"]
async fn explicitly_disabled_host_does_not_backfill_loss() { unavailable_loss(true).await; }

async fn unavailable_loss(disabled: bool) {
    let f = Fixture::new().await;
    let root = std::env::temp_dir().join(format!("killmark-disabled-{}", crate::handshake::random_u64()));
    let result = catch_scenario(async {
        let corps: Vec<_> = f.world.sde().npc_corporations.iter().filter(|corp| corp.corporation_id > 0).take(2).map(|corp| corp.corporation_id).collect();
        assert_eq!(corps.len(), 2);
        f.corporations(corps[0], [corps[1], corps[1]]).await;
        if disabled {
            let mut config = infinity_config::Config::default();
            config.lua.enabled = false;
            let hub = crate::chat::Hub::new("test", f.db.clone(), f.world.clone());
            crate::lua::start(&config, &f.db, f.world.sde(), &f.world, &hub).await.unwrap();
        }
        assert!(!crate::lua::enabled());
        assert!(f.hit(0, [1e30; 4], true).await.unwrap().unwrap().lethal);
        assert_eq!(infinity_storage::dao::items::ship_appearance::load(&f.db, f.attacker_ships[0]).await.unwrap().unwrap().player_kills, 0);
        assert_eq!(crate::db::outbox::tests::events(&f.db, "LossSettled", f.owner).await.len(), 1);
        crate::services::tests::fixture::start_killmark_host(&root, &f.db, f.world.sde(), &f.world).await;
        assert!(crate::lua::enabled());
        assert!(f.hit(0, [1e30; 4], true).await.unwrap().is_none());
        assert_eq!(infinity_storage::dao::items::ship_appearance::load(&f.db, f.attacker_ships[0]).await.unwrap().unwrap().player_kills, 0);
        assert_eq!(crate::db::outbox::tests::events(&f.db, "LossSettled", f.owner).await.len(), 1);
    }).await;
    let _ = std::fs::remove_dir_all(root);
    f.cleanup().await;
    if let Err(panic) = result { std::panic::resume_unwind(panic); }
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run serially"]
async fn concurrent_insured_lethal_hits_commit_one_winner_and_one_payout() {
    let f = Fixture::new().await;
    let result = catch_scenario(async {
    let payout = f.insured().await;
    let (a, b) = tokio::join!(f.hit(0, [1e30; 4], true), f.hit(1, [1e30; 4], true));
    let (a, b) = (a.ok().unwrap(), b.ok().unwrap());
    assert_ne!(a.is_some(), b.is_some());
    let (winner, source) = if let Some(winner) = a.as_ref() { (winner, f.source(0)) } else { (b.as_ref().unwrap(), f.source(1)) };
    assert!(winner.lethal);
    assert_loss(&f, payout, winner, &source).await;
    let later = f.hit(1, [0.0; 4], true).await.ok().unwrap();
    assert!(later.is_none());
    assert_loss(&f, payout, winner, &source).await;
    }).await;
    f.cleanup().await;
    if let Err(panic) = result { std::panic::resume_unwind(panic); }
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run serially"]
async fn serialization_failure_inside_loss_retries_real_damage_once() {
    let f = Fixture::new().await;
    let name = format!("durable_loss_fault_{}", f.ship);
    let sequence = format!("game.{name}_seq");
    let function = format!("game.{name}_fn");
    let (mut sequence_created, mut function_created, mut trigger_created) = (false, false, false);
    let result = catch_scenario(async {
    let prefix = "durable_loss_fault_";
    for query in [
        "SELECT format('DROP TRIGGER IF EXISTS %I ON %I.%I', t.tgname, n.nspname, c.relname) AS statement FROM pg_catalog.pg_trigger t JOIN pg_catalog.pg_class c ON c.oid=t.tgrelid JOIN pg_catalog.pg_namespace n ON n.oid=c.relnamespace WHERE n.nspname='game' AND NOT t.tgisinternal AND left(t.tgname, length($1))=$1",
        "SELECT format('DROP FUNCTION IF EXISTS %I.%I(%s)', n.nspname, p.proname, pg_catalog.pg_get_function_identity_arguments(p.oid)) AS statement FROM pg_catalog.pg_proc p JOIN pg_catalog.pg_namespace n ON n.oid=p.pronamespace WHERE n.nspname='game' AND p.prokind='f' AND left(p.proname, length($1))=$1",
        "SELECT format('DROP SEQUENCE IF EXISTS %I.%I', n.nspname, c.relname) AS statement FROM pg_catalog.pg_class c JOIN pg_catalog.pg_namespace n ON n.oid=c.relnamespace WHERE n.nspname='game' AND c.relkind='S' AND left(c.relname, length($1))=$1",
    ] {
        for row in f.db.query(query, &[&prefix]).await.unwrap() {
            let statement: String = row.get("statement");
            f.db.execute(&statement, &[]).await.unwrap();
        }
    }
    let payout = f.insured().await;
    let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel();
    f.world.register_pilot(f.owner, sender);
    f.world.set_online_session(f.owner, Some(infinity_core::session::OnlineSession { corp_account_key: None, character_id: f.owner, user_id: None, session_id: 1, ship_id: Some(f.ship), station_id: None, system_id: Some(f.system), corporation_id: Some(1), alliance_id: None, faction_id: None, fleet_id: None, role: 0, corporation_role: 0 }));
    f.db.execute(&format!("CREATE SEQUENCE {sequence}"), &[]).await.unwrap();
    sequence_created = true;
    f.db.execute(&format!("CREATE FUNCTION {function}() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN IF NEW.victim_item_id = {} THEN IF NOT EXISTS (SELECT 1 FROM game.repairable_recovery_groups g JOIN game.repairable_recovery_items m ON m.group_id=g.group_id JOIN game.item_service_life l ON l.item_id=m.item_id WHERE g.source_item_id=NEW.victim_item_id AND m.item_id=NEW.victim_item_id) THEN RAISE EXCEPTION 'capture missing'; END IF; IF nextval('{sequence}') = 1 THEN RAISE EXCEPTION 'fixture serialization failure' USING ERRCODE = '40001'; END IF; END IF; RETURN NEW; END $$", f.ship), &[]).await.unwrap();
    function_created = true;
    f.db.execute(&format!("CREATE TRIGGER {name} BEFORE INSERT ON game.killmails FOR EACH ROW EXECUTE FUNCTION {function}()"), &[]).await.unwrap();
    trigger_created = true;
    let ship = f.ship;
    let prehit = f.world.with(f.system, move |s| s.combat_condition_snapshot(ship).unwrap().single().unwrap().clone()).await.unwrap();
    let original = infinity_storage::dao::items::repairable_ship::capture_many(&f.db, &[infinity_storage::dao::repairable_ship::ItemId::new(f.ship).unwrap()]).await.unwrap().remove(0);
    let result = f.hit(0, [1e30; 4], true).await;
    let count: i64 = f.db.query_one(&format!("SELECT last_value FROM {sequence}"), &[]).await.unwrap().get("last_value");
    let winner = result.ok().unwrap().unwrap();
    assert_eq!(count, 2);
    assert!(winner.lethal && winner.dealt > 0.0);
    assert_loss(&f, payout, &winner, &f.source(0)).await;
    let selection = infinity_storage::dao::repairable_ship::list_owned(&f.db, f.owner).await.unwrap().remove(0);
    let lethal_at = match crate::db::outbox::tests::events(&f.db, "LossSettled", f.owner).await.as_slice() { [crate::lua::events::GameEvent::LossSettled { occurred_at, .. }] => *occurred_at, events => panic!("expected one LossSettled event, got {events:?}") };
    assert_eq!((&selection.group.shape, selection.group.beneficiary, selection.group.system), (&original, f.owner, f.system));
    assert_eq!(selection.group.occurred_at, lethal_at);
    assert_eq!(selection.group.payment_expires_at, lethal_at + infinity_config::game().repairable_ship.payment_retention_days * infinity_core::consts::FILETIME_DAY);
    assert_eq!(selection.items[0].repair_completed_at, lethal_at + infinity_core::time::filetime_ticks_from_ms(infinity_core::time::seconds_to_ms_f64(f.world.sde().repairable_ship.repair_seconds(f.ship_type).unwrap())));
    let later = f.hit(1, [0.0; 4], true).await.ok().unwrap();
    assert!(later.is_none());
    assert_loss(&f, payout, &winner, &f.source(0)).await;
    let mut destroyed = 0;
    let mut changes = 0;
    let mut recovery_notices = [0, 0];
    while let Ok((event, payload)) = receiver.try_recv() {
        destroyed += usize::from(event == "__ship_destroyed");
        if event == "__ship_destroyed" {
            assert_eq!(selection.group.position, std::array::from_fn(|i| match &payload[i + 1] { Value::Float(value) => Some(*value), _ => panic!("expected destroyed ship position") }));
        }
        changes += usize::from(event == "OnModuleAttributeChanges");
        recovery_notices[0] += usize::from(event == "OnItemServiceLifeDamageChanged");
        recovery_notices[1] += usize::from(event == "OnAddRecoveryGroup");
        if event == "OnModuleAttributeChanges" {
            let [Value::List(rows)] = payload.as_slice() else { panic!("expected change list") };
            let ids = [ATTR_SHIELD_CHARGE, ATTR_ARMOR_DAMAGE, ATTR_HULL_DAMAGE];
            let expected_new = [0.0, prehit.stats.max[1], prehit.stats.max[2]];
            let expected_old = [prehit.now[0], prehit.stats.max[1] - prehit.now[1], prehit.stats.max[2] - prehit.now[2]];
            assert_eq!(rows.len(), 3);
            for (i, change) in rows.iter().enumerate() {
                let row = crate::services::tests::fixture::attribute_change_fields(change);
                assert_eq!(&row[..4], &[Value::str("OnModuleAttributeChange"), Value::Int(f.owner), Value::Int(f.ship), Value::Int(i64::from(ids[i]))]);
                assert_eq!(row[5], Value::Float(expected_new[i]));
                let Value::Float(old) = &row[6] else { panic!("expected old value") };
                if i == 0 {
                    assert!(*old >= expected_old[i] && *old <= prehit.stats.max[i]);
                } else {
                    assert_eq!(*old, expected_old[i]);
                }
                assert_eq!(row[7], Value::None);
            }
        }
    }
    assert_eq!(recovery_notices, [1, 1]);
    assert_eq!((destroyed, changes), (1, 1));
    }).await;
    let mut cleanup_errors = Vec::new();
    if trigger_created {
        if let Err(error) = f.db.execute(&format!("DROP TRIGGER {name} ON game.killmails"), &[]).await { cleanup_errors.push(error.to_string()); }
    }
    if function_created {
        if let Err(error) = f.db.execute(&format!("DROP FUNCTION {function}()"), &[]).await { cleanup_errors.push(error.to_string()); }
    }
    if sequence_created {
        if let Err(error) = f.db.execute(&format!("DROP SEQUENCE {sequence}"), &[]).await { cleanup_errors.push(error.to_string()); }
    }
    f.cleanup().await;
    assert!(cleanup_errors.is_empty(), "fixture DDL cleanup failed: {cleanup_errors:?}");
    if let Err(panic) = result { std::panic::resume_unwind(panic); }
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run serially"]
async fn typed_hit_notifies_immediately_and_checkpoints_all_layers() {
    let f = Fixture::new().await;
    let result = catch_scenario(async {
    let fit = Fit::load_in_space(&f.db, &f.world, f.system, f.owner, f.ship).await.ok().unwrap();
    let stats = ShipStats::from_fit(&fit.dogma, Key::Ship);
    let gate = f.world.lock_condition_snapshot(f.system).await.unwrap();
    let ids = [ATTR_SHIELD_CHARGE, ATTR_ARMOR_DAMAGE, ATTR_HULL_DAMAGE];
    let old = [1.0, stats.max[1] - 1.0, 0.0];
    let at = filetime_now() + 60 * FILETIME_SECOND;
    assert_eq!(items::dogma::save_conditions(&f.db, f.system, &ids, &[(f.ship, old, at)]).await.unwrap(), vec![f.ship]);
    let ship = f.ship;
    let seeded = Condition { stats: stats.clone(), now: [old[0], 1.0, stats.max[2]], shield_at: at };
    f.world.with(f.system, move |s| s.install_condition(ship, seeded, fit)).await.unwrap();
    let before_rows = items::dogma::overrides(&f.db, f.ship).await.unwrap().iter()
        .map(|r| (r.attribute_id, r.value, r.updated_at)).collect::<Vec<_>>();
    let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel();
    f.world.register_pilot(f.owner, sender);
    assert!(f.hit(1, [1e30; 4], false).await.ok().unwrap().is_none());
    assert!(receiver.try_recv().is_err());
    let raw = 1.0 / stats.resonance[0][0] + 1.0 / stats.resonance[1][0] + stats.max[2] * 0.1 / stats.resonance[2][0];
    let before = filetime_now();
    let hit = f.hit(0, [raw, 0.0, 0.0, 0.0], true).await.ok().unwrap().unwrap();
    let after = filetime_now();
    let condition = f.world.with(f.system, move |s| s.combat_condition_snapshot(ship).unwrap().single().unwrap().clone()).await.unwrap();
    let values = [condition.now[0], condition.stats.max[1] - condition.now[1], condition.stats.max[2] - condition.now[2]];
    assert!(!hit.lethal && hit.dealt > 0.0);
    assert!(values[0] < old[0] && values[1] > old[1] && values[2] > old[2]);
    let rows = items::dogma::overrides(&f.db, f.ship).await.unwrap();
    assert_eq!(rows.iter().map(|r| (r.attribute_id, r.value, r.updated_at)).collect::<Vec<_>>(), before_rows);
    assert!((hit.dealt - ((old[0] - values[0]) + (values[1] - old[1]) + (values[2] - old[2]))).abs() < 1e-8);
    let (event, payload) = receiver.try_recv().unwrap();
    assert_eq!(event, "OnModuleAttributeChanges");
    let [Value::List(changes)] = payload.as_slice() else { panic!("expected change list") };
    assert_eq!(changes.len(), 3);
    for i in 0..3 {
        let row = crate::services::tests::fixture::attribute_change_fields(&changes[i]);
        assert_eq!(&row[..4], &[Value::str("OnModuleAttributeChange"), Value::Int(f.owner), Value::Int(f.ship), Value::Int(i64::from(ids[i]))]);
        let Value::Float(value) = &row[5] else { panic!("expected new value") };
        assert!((*value - values[i]).abs() < 1e-8);
        let Value::Float(previous) = &row[6] else { panic!("expected old value") };
        assert!((*previous - old[i]).abs() < 1e-8);
        assert_eq!(row[7], Value::None);
    }
    drop(gate);
    f.world.flush_positions().await.unwrap();
    let rows = items::dogma::overrides(&f.db, f.ship).await.unwrap();
    let saved = ids.map(|id| rows.iter().find(|row| row.attribute_id == id).unwrap().value);
    assert!(saved[0] >= values[0]);
    assert!((saved[1] - values[1]).abs() < 1e-8);
    assert!((saved[2] - values[2]).abs() < 1e-8);
    let timestamp = rows.iter().find(|row| row.attribute_id == ATTR_SHIELD_CHARGE).unwrap().updated_at;
    assert!(timestamp >= before && timestamp >= after);
    let fit = Fit::load_in_space(&f.db, &f.world, f.system, f.owner, f.ship).await.ok().unwrap();
    let reloaded = prepare_condition_with_fit(&f.db, f.ship, &fit.dogma).await.ok().unwrap().fractions();
    assert!((reloaded[1] - (1.0 - values[1] / stats.max[1])).abs() < 1e-9);
    assert!((reloaded[2] - (1.0 - values[2] / stats.max[2])).abs() < 1e-9);
    let elapsed = filetime_now() - 60 * FILETIME_SECOND;
    assert_eq!(items::dogma::save_conditions(&f.db, f.system, &ids,
        &[(f.ship, [stats.max[0] * 0.25, values[1], values[2]], elapsed)]).await.unwrap(), vec![f.ship]);
    let recharged = prepare_condition_with_fit(&f.db, f.ship, &fit.dogma).await.ok().unwrap().fractions();
    assert!(recharged[0] > 0.25 && recharged[0] <= 1.0);
    assert!((recharged[1] - reloaded[1]).abs() < 1e-9 && (recharged[2] - reloaded[2]).abs() < 1e-9);
    }).await;
    f.cleanup().await;
    if let Err(panic) = result { std::panic::resume_unwind(panic); }
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run serially"]
async fn position_failure_rolls_back_condition_and_retries_both() {
    let f = Fixture::new().await;
    let name = format!("combat_checkpoint_fault_{}", f.ship);
    let function = format!("game.{name}_fn");
    let (mut function_created, mut trigger_created) = (false, false);
    let result = catch_scenario(async {
        let gate = f.world.lock_condition_snapshot(f.system).await.unwrap();
        let rows = items::dogma::overrides(&f.db, f.ship).await.unwrap();
        let before = rows.iter().map(|r| (r.attribute_id, r.value, r.updated_at)).collect::<Vec<_>>();
        let initial = f.db.query_one("SELECT x,y,z FROM game.items WHERE item_id=$1", &[&f.ship]).await.unwrap();
        let initial_pos = [initial.get::<_, f64>("x"), initial.get::<_, f64>("y"), initial.get::<_, f64>("z")];
        let ship = f.ship;
        f.world.with(f.system, move |s| s.command(ship, |ball, _, _| {
            ball.pos = [1e12; 3];
            ball.vel = [0.0; 3];
            Vec::new()
        })).await.unwrap();
        assert!(f.world.after(f.system, 2_000).await);
        let selected_pos = f.world.with(f.system, move |s| s.ball(ship).unwrap().pos).await.unwrap();
        assert_ne!(selected_pos, initial_pos);
        let hit = f.hit(0, [1.0, 0.0, 0.0, 0.0], true).await.ok().unwrap().unwrap();
        assert!(hit.dealt > 0.0 && !hit.lethal);
        f.db.execute(&format!("CREATE FUNCTION {function}() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN IF NEW.item_id = {} THEN RAISE EXCEPTION 'fixture position failure'; END IF; RETURN NEW; END $$", f.ship), &[]).await.unwrap();
        function_created = true;
        f.db.execute(&format!("CREATE TRIGGER {name} BEFORE UPDATE OF x ON game.items FOR EACH ROW EXECUTE FUNCTION {function}()"), &[]).await.unwrap();
        trigger_created = true;
        drop(gate);
        assert!(f.world.flush_positions().await.is_err());
        assert!(crate::db::outbox::tests::events(&f.db, "ShipLost", f.owner).await.is_empty());
        let rows = items::dogma::overrides(&f.db, f.ship).await.unwrap();
        assert_eq!(rows.iter().map(|r| (r.attribute_id, r.value, r.updated_at)).collect::<Vec<_>>(), before);
        let rolled_back = f.db.query_one("SELECT x,y,z FROM game.items WHERE item_id=$1", &[&f.ship]).await.unwrap();
        assert_eq!([rolled_back.get::<_, f64>("x"), rolled_back.get::<_, f64>("y"), rolled_back.get::<_, f64>("z")], initial_pos);
        assert!(f.world.with(f.system, move |s| { let at = s.combat_fact_time(); s.capture_dirty_condition(ship, true, at).is_some() }).await.unwrap());
        f.db.execute(&format!("DROP TRIGGER {name} ON game.items"), &[]).await.unwrap();
        trigger_created = false;
        f.db.execute(&format!("DROP FUNCTION {function}()"), &[]).await.unwrap();
        function_created = false;
        f.world.flush_positions().await.unwrap();
        let rows = items::dogma::overrides(&f.db, f.ship).await.unwrap();
        assert_ne!(rows.iter().map(|r| (r.attribute_id, r.value, r.updated_at)).collect::<Vec<_>>(), before);
        let saved = f.db.query_one("SELECT x,y,z FROM game.items WHERE item_id=$1", &[&f.ship]).await.unwrap();
        assert_eq!([saved.get::<_, f64>("x"), saved.get::<_, f64>("y"), saved.get::<_, f64>("z")], selected_pos);
        assert_eq!(f.world.with(f.system, move |s| s.ball(ship).unwrap().pos).await.unwrap(), selected_pos);
        assert!(!f.world.with(f.system, move |s| { let at = s.combat_fact_time(); s.capture_dirty_condition(ship, true, at).is_some() }).await.unwrap());
        assert!(crate::db::outbox::tests::events(&f.db, "ShipLost", f.owner).await.is_empty());
    }).await;
    let mut cleanup_errors = Vec::new();
    if trigger_created {
        if let Err(error) = f.db.execute(&format!("DROP TRIGGER {name} ON game.items"), &[]).await { cleanup_errors.push(error.to_string()); }
    }
    if function_created {
        if let Err(error) = f.db.execute(&format!("DROP FUNCTION {function}()"), &[]).await { cleanup_errors.push(error.to_string()); }
    }
    f.cleanup().await;
    assert!(cleanup_errors.is_empty(), "fixture DDL cleanup failed: {cleanup_errors:?}");
    if let Err(panic) = result { std::panic::resume_unwind(panic); }
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run serially"]
async fn checkpoint_location_miss_keeps_condition_dirty_until_retry() {
    let f = Fixture::new().await;
    let result = catch_scenario(async {
        let gate = f.world.lock_condition_snapshot(f.system).await.unwrap();
        let before = items::dogma::overrides(&f.db, f.ship).await.unwrap().iter()
            .map(|r| (r.attribute_id, r.value, r.updated_at)).collect::<Vec<_>>();
        let hit = f.hit(0, [1.0, 0.0, 0.0, 0.0], true).await.ok().unwrap().unwrap();
        assert!(hit.dealt > 0.0 && !hit.lethal);
        f.db.execute("UPDATE game.items SET location_id=$2 WHERE item_id=$1", &[&f.ship, &f.owner]).await.unwrap();
        drop(gate);
        f.world.flush_positions().await.unwrap();
        let rows = items::dogma::overrides(&f.db, f.ship).await.unwrap();
        assert_eq!(rows.iter().map(|r| (r.attribute_id, r.value, r.updated_at)).collect::<Vec<_>>(), before);
        assert!(crate::db::outbox::tests::events(&f.db, "ShipLost", f.owner).await.is_empty());
        let ship = f.ship;
        assert!(f.world.with(f.system, move |s| { let at = s.combat_fact_time(); s.capture_dirty_condition(ship, true, at).is_some() }).await.unwrap());
        f.db.execute("UPDATE game.items SET location_id=$2 WHERE item_id=$1", &[&f.ship, &f.system]).await.unwrap();
        f.world.flush_positions().await.unwrap();
        assert!(!f.world.with(f.system, move |s| { let at = s.combat_fact_time(); s.capture_dirty_condition(ship, true, at).is_some() }).await.unwrap());
        let rows = items::dogma::overrides(&f.db, f.ship).await.unwrap();
        assert_ne!(rows.iter().map(|r| (r.attribute_id, r.value, r.updated_at)).collect::<Vec<_>>(), before);
    }).await;
    f.db.execute("UPDATE game.items SET location_id=$2 WHERE item_id=$1", &[&f.ship, &f.system]).await.unwrap();
    f.cleanup().await;
    if let Err(panic) = result { std::panic::resume_unwind(panic); }
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run serially"]
async fn loss_fault_leaves_captured_slot_unknown_until_fresh_reseed() {
    let f = Fixture::new().await;
    let (name, function) = (format!("durable_loss_loaded_{}", f.ship), format!("game.durable_loss_loaded_fn_{}", f.ship));
    let charge_type = f.world.sde().types.iter().find(|t| t.category_id == Some(infinity_core::consts::CATEGORY_CHARGE)).unwrap().type_id;
    let module = items::creation::rookie_ship(&f.db, f.weapon_type, f.owner, f.ship, FLAG_HI_SLOT_FIRST).await.unwrap();
    assert!(infinity_storage::dao::items::combat::apply_loads(&f.db, f.ship, &[(module, FLAG_HI_SLOT_FIRST, charge_type, 8, 0, None)]).await.unwrap());
    let key = items::charges::LoadedSlotKey { ship: f.ship, module, flag: FLAG_HI_SLOT_FIRST };
    let result = catch_scenario(async { tokio::time::timeout(std::time::Duration::from_secs(30), async {
        let fit = Fit::load_in_space(&f.db, &f.world, f.system, f.owner, f.ship).await.ok().unwrap();
        f.db.execute(&format!("CREATE FUNCTION {function}() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RAISE EXCEPTION 'fixture loaded loss fault'; END $$"), &[]).await.unwrap();
        f.db.execute(&format!("CREATE TRIGGER {name} BEFORE UPDATE ON game.module_charges FOR EACH ROW WHEN (NEW.ship_id = {}) EXECUTE FUNCTION {function}()", f.ship), &[]).await.unwrap();
        f.world.with(f.system, move |s| {
            let stats = ShipStats::from_fit(&fit.dogma, Key::Ship);
            s.install_condition(f.ship, Condition { now: stats.max, stats, shield_at: filetime_now() }, fit);
            let permit = s.hold_loaded_use(f.ship, module).unwrap();
            assert!(s.consume_loaded(permit).is_some()); }).await.unwrap();
        let (mut client, connection) = crate::tests::database::test_database().to_pg_config().unwrap().connect(tokio_postgres::NoTls).await.unwrap();
        tokio::spawn(async move { let _ = connection.await; });
        let hull = client.transaction().await.unwrap();
        infinity_storage::dao::items::ship::lock_reload_ship(&hull, f.ship).await.unwrap();
        let hull_pid: i32 = hull.query_one("SELECT pg_backend_pid() AS pid", &[]).await.unwrap().get("pid");
        let (mut queued_client, queued_connection) = crate::tests::database::test_database().to_pg_config().unwrap().connect(tokio_postgres::NoTls).await.unwrap();
        tokio::spawn(async move { let _ = queued_connection.await; });
        let queued = queued_client.transaction().await.unwrap();
        let queued_pid: i32 = queued.query_one("SELECT pg_backend_pid() AS pid", &[]).await.unwrap().get("pid");
        let mut hit = std::pin::pin!(f.hit(0, [1e30; 4], true));
        loop {
            std::future::poll_fn(|cx| { assert!(hit.as_mut().poll(cx).is_pending()); std::task::Poll::Ready(()) }).await;
            // The shared preparation's first wait is its item union lock, whose
            // statement names the full column list rather than only item_id.
            if f.db.query_one("SELECT EXISTS (SELECT 1 FROM pg_stat_activity WHERE $1 = ANY(pg_blocking_pids(pid)) AND wait_event_type='Lock' AND query LIKE 'SELECT item_id%FROM game.items%') AS blocked", &[&hull_pid]).await.unwrap().get::<_, bool>("blocked") { break; }
            tokio::task::yield_now().await; }
        {
            let mut queued_lock = std::pin::pin!(infinity_storage::dao::items::ship::lock_reload_ship(&queued, f.ship));
            loop {
                std::future::poll_fn(|cx| { assert!(queued_lock.as_mut().poll(cx).is_pending()); std::task::Poll::Ready(()) }).await;
                if f.db.query_one("SELECT EXISTS (SELECT 1 FROM pg_stat_activity WHERE pid=$1 AND wait_event_type='Lock' AND cardinality(pg_blocking_pids(pid)) > 0 AND query LIKE 'SELECT item_id FROM game.items%') AS blocked", &[&queued_pid]).await.unwrap().get::<_, bool>("blocked") { break; }
                tokio::task::yield_now().await; }
            hull.commit().await.unwrap();
            queued_lock.await.unwrap();
        }
        // The loss transaction held the hull lock from its shared preparation, so the
        // queued waiter takes it on rollback and blocks the fresh reseed instead.
        loop {
            std::future::poll_fn(|cx| { assert!(hit.as_mut().poll(cx).is_pending()); std::task::Poll::Ready(()) }).await;
            if f.db.query_one("SELECT EXISTS (SELECT 1 FROM pg_stat_activity WHERE $1 = ANY(pg_blocking_pids(pid)) AND wait_event_type='Lock' AND query LIKE 'SELECT item_id FROM game.items%') AS blocked", &[&queued_pid]).await.unwrap().get::<_, bool>("blocked") { break; }
            tokio::task::yield_now().await; }
        assert_eq!(f.world.with(f.system, move |s| (s.unknown_loaded_keys().contains(&key), s.loaded_effective(f.ship, module).is_none())).await.unwrap(), (true, true));
        let [(item, generation, token)] = f.world.with(f.system, move |s| s.pending_reconciliations()).await.unwrap()[..] else { panic!("expected one retained dying loss") };
        // The failed attempt already ran the shared preparation in the same
        // transaction: its frozen source is the victim's original physical
        // source, and the rollback below leaves no loss side effect.
        let frozen = f.world.with(f.system, move |s| s.player_loss_context(item, token, generation)
            .and_then(|context| infinity_core::poison::lock_or_exit(context.recovery_source.lock()).clone()))
            .await.unwrap().expect("preparation froze the original loss source");
        assert_eq!((frozen.kind, frozen.shape.item.get(), frozen.beneficiary, frozen.system),
            (infinity_storage::dao::repairable_ship::SourceKind::PilotedShip, f.ship, f.owner, f.system));
        queued.commit().await.unwrap();
        let error = hit.await.unwrap_err();
        assert!(format!("{error:?}").contains("fixture loaded loss fault"));
        assert!(crate::db::outbox::tests::events(&f.db, "ShipLost", f.owner).await.is_empty());
        assert_eq!(f.world.with(f.system, move |s| s.loaded_effective(f.ship, module)).await.unwrap().map(|v| (v.1, v.2)), Some((charge_type, 8)));
        f.db.execute(&format!("DROP TRIGGER {name} ON game.module_charges"), &[]).await.unwrap();
        assert_eq!(f.world.with(f.system, move |s| s.combat_phase(f.ship)).await.unwrap(), Some(crate::space::combat::CombatPhase::Live));
        assert!(f.world.with(f.system, move |s| s.pending_reconciliations()).await.unwrap().is_empty());
        assert!(f.world.with(f.system, move |s| s.unknown_loaded_keys().is_empty()).await.unwrap());
        assert_eq!(characters::selection::ship_id(&f.db, f.owner).await.unwrap(), Some(f.ship));
        assert!(crate::db::outbox::tests::events(&f.db, "ShipLost", f.owner).await.is_empty());
        assert_eq!(f.db.query_one("SELECT count(*) AS killmail_count FROM game.killmails WHERE victim_item_id=$1", &[&f.ship]).await.unwrap().get::<_, i64>("killmail_count"), 0); }).await.expect("loss recovery barriers timed out") }).await;
    f.db.execute(&format!("DROP TRIGGER IF EXISTS {name} ON game.module_charges"), &[]).await.unwrap();
    f.db.execute("DELETE FROM game.module_charges WHERE ship_id=$1", &[&f.ship]).await.unwrap();
    f.db.execute(&format!("DROP FUNCTION IF EXISTS {function}()"), &[]).await.unwrap();
    f.cleanup().await;
    if let Err(panic) = result { std::panic::resume_unwind(panic); }
}
