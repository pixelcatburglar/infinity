//! Complete production graphs using real missile magazines and committed kills.
//! No target is removed, damaged or marked dead by this test; the common paid
//! player-combat helper must defeat every member from its production health.
use super::{Fixture, initial, navigation, events::Events};
use super::super::{session, native, mto_capture::Capture};
use crate::services::tests::fixture::combat as weapons;
use infinity_storage::dao::{dungeon_instances as instances, mercenary_den_activities as activities,
    mercenary_dens as dens, items};
use infinity_service::identity::Identity;
use marshal::Value;
use std::time::Duration;

pub(super) async fn run_template(f:&Fixture,index:usize,phase:&'static str,
    levels:(i64,i64,i64),deltas:[i64;3]) {
    let began=std::time::Instant::now();
    let world=initial::prepare(f,&[index],levels,3600,0,&[]).await;
    assert_eq!(world.offers[0].template_id,[12356,12367,12368,12369][index]);
    f.admit_mto(world.den.system_id).await;
    let (mut owner,_peer,mut traffic)=session::connect(f,0).await;
    let (mut competitor,_other_peer,_other_traffic)=session::connect(f,1).await;
    let loadout=super::loadout::current(f,0).await;
    let competitor_loadout=super::loadout::current(f,1).await;
    let mut capture=Capture::new(phase);
    let mut events=Events::default();
    let mut stream=crate::gateway::tests::notice_stream(&f.resources.world,[9;16],f.ids.characters[0],4096);
    let instance=initial::start(f,&owner,&world.offers[0],&mut capture,&mut events).await;
    navigation::expect(f,&instance,&mut events).await;
    events.terminal(&world.offers[0],deltas);
    eprintln!("MTO phase={phase} step=before-real-warp elapsed={:?}",began.elapsed());
    navigation::enter_pair(f,&mut owner,&mut competitor,&instance,&mut capture,"template").await;
    let site=infinity_storage::dao::exploration::lock_site(&f.resources.db,instance.site_id).await.unwrap().unwrap();
    assert!(site.in_space,"first real entry exposes the contestable sensor anomaly");
    clear(f,&mut owner,&loadout,&instance,Some((&mut competitor,&competitor_loadout))).await;
    assert_result(f,&world.offers[0],deltas).await;
    eprintln!("MTO phase={phase} step=real-combat-complete elapsed={:?}",began.elapsed());
    take_boss_loot(f,&mut owner,&instance).await;
    eprintln!("MTO phase={phase} step=real-loot-complete elapsed={:?}",began.elapsed());
    tokio::join!(
        navigation::exit(f,&mut owner,&instance),
        navigation::exit(f,&mut competitor,&instance));
    events.drain(&mut capture,&mut stream.rx,&mut traffic);
    let den=dens::get(&f.resources.db,world.den.item_id).await.unwrap().unwrap();
    assert_eq!((den.development,den.anarchy,den.infomorphs),
        (levels.0+deltas[0],levels.1+deltas[1],levels.2+deltas[2]));
    // Settlement must update the actual skyhook and network in the same commit,
    // before a gateway read can perform any opportunistic reconciliation.
    let definitions = crate::services::skyhooks::production::current().unwrap();
    let infrastructure = infinity_storage::dao::sov_upgrades::read(&f.resources.db,
        world.hub).await.unwrap().unwrap();
    let workforce = crate::services::skyhooks::queries::local_harvest(&f.resources.db, den.system_id, &definitions).await.unwrap().1;
    assert_eq!(infrastructure.workforce, workforce);
    if deltas[2]==350 {
    let policy = super::super::service::production::current().unwrap();
    let mut offline = den.clone();
    super::super::service::production::advance(&mut offline,
        den.production_at + policy.production_seconds * infinity_core::consts::FILETIME_SECOND, &policy).unwrap();
    assert_eq!(offline.infomorphs, 30350, "passive production preserves an already-earned above-soft-cap reward");
    assert_eq!(offline.production_ordinal, den.production_ordinal + 1);
    let hull = f.resources.world.ball(den.system_id, owner.session.int("shipid").unwrap()).await.unwrap();
    let ball = f.resources.world.ball(den.system_id, den.item_id).await.unwrap();
    session::place(f, &mut owner, den.system_id, [ball.pos[0]+f64::from(ball.radius)+f64::from(hull.radius)+50.0,ball.pos[1],ball.pos[2]]).await;
    let ship = owner.session.int("shipid").unwrap();
    let cargo = items::loading::load_items(&f.resources.db, items::loading::ItemQuery::Location(ship)).await.unwrap()
        .iter().filter(|item| item.type_id == policy.infomorph_type).map(|item|item.quantity).sum::<i64>();
    let args = [Value::Int(den.item_id), Value::str("mercenaryDen"), Value::str("ExtractInfomorphsToShip"),
        Value::Int(i64::from(infinity_core::consts::FLAG_CARGO)), Value::Int(351)];
    assert_eq!(native::call(&mut owner, "beyonce", "CallComponentFromClient", &args, true,
        Some(&Value::Int(den.system_id)), &Value::None).await.unwrap(), Value::Int(351));
    let extracted = dens::get(&f.resources.db, den.item_id).await.unwrap().unwrap();
    assert_eq!(extracted.infomorphs, 29999);
    let actual = items::loading::load_items(&f.resources.db, items::loading::ItemQuery::Location(ship)).await.unwrap()
        .iter().filter(|item| item.type_id == policy.infomorph_type).map(|item|item.quantity).sum::<i64>();
    assert_eq!(actual-cargo, 351, "earned overflow and original stock remain conserved on real extraction");
    let mut resumed = extracted.clone();
    super::super::service::production::advance(&mut resumed,
        extracted.production_at + policy.production_seconds * infinity_core::consts::FILETIME_SECOND, &policy).unwrap();
    assert_eq!(resumed.infomorphs, 30000, "passive generation resumes below its soft cap");
    }
    for name in ["OnEnteringDungeonRoom", "OnDungeonValues", "OnDungeonCompleted", "OnExitingDungeon"] {
        assert!(events.seen.contains(name), "real {name} must reach the owner");
    }
    assert!(events.seen.contains("eve_public.sovereignty.mercenaryden.activity.api.CompletedNotice"));
    assert!(events.seen.contains("eve_public.sovereignty.mercenaryden.activity.api.StartedNotice"));
    capture.save();
    owner.leave_world().await.unwrap(); competitor.leave_world().await.unwrap();
    eprintln!("MTO phase={phase} step=players-exited elapsed={:?}",began.elapsed());
}

pub(super) async fn clear(f: &Fixture, owner: &mut crate::client::Client, loadout: &weapons::Loadout,
    instance: &instances::Instance, mut competitor: Option<(&mut crate::client::Client, &weapons::Loadout)>) {
    let pin = crate::lua::retained_content("mercenary_activities", &instance.content_version).unwrap();
    let definition = &pin.mercenary_activities().unwrap().dungeons.sites[&instance.template_id];
    let members = instances::members(&f.resources.db, instance.site_id).await.unwrap();
    let system = instance.system_id;
    let ship = owner.session.int("shipid").unwrap();
    let before = ammunition(f, system, ship, loadout).await;
    for (index, wave) in definition.waves.iter().enumerate() {
        assert_eq!(members.iter().filter(|m| m.wave_key == wave.key).count(), wave.spawns.len(),
            "every original production spawn remains required");
        let required: Vec<_> = members.iter().filter(|m| m.wave_key == wave.key && !m.dead).collect();
        for member in required {
            let target = member.npc_id;
            tokio::time::timeout(Duration::from_secs(10), async {
                while f.resources.world.ball(system, target).await.is_none() {
                    assert!(f.resources.world.after(system, 100).await);
                }
            }).await.expect("only real gate arrival and preceding committed kills activate a wave");
            assert!(!instances::members(&f.resources.db, instance.site_id).await.unwrap().iter().find(|m| m.npc_id == target).unwrap().dead);
            let future: Vec<_> = members.iter().filter(|m| definition.waves[index+1..].iter().any(|w| w.key == m.wave_key)).map(|m| m.npc_id).collect();
            assert!(f.resources.world.with(system, move |s| future.iter().all(|id| !s.contains(*id))).await.unwrap(), "future waves cannot pre-spawn");
            if index > 0 && competitor.is_some() {
                let (other, other_fit) = competitor.as_mut().unwrap();
                let ((), ()) = tokio::join!(
                    super::loadout::approach(f, owner, loadout, target),
                    super::loadout::approach(f, &mut **other, other_fit, target));
                tokio::join!(super::loadout::ready(owner,loadout),super::loadout::ready(&mut **other,other_fit));
                super::loadout::audit(f, system, owner.session.int("shipid").unwrap(), target, loadout).await;
                super::loadout::audit(f, system, other.session.int("shipid").unwrap(), target, other_fit).await;
                tokio::join!(weapons::kill(owner, loadout, target), weapons::kill(&mut **other, other_fit, target));
            } else {
                let (client, fit) = match competitor.as_mut() {
                    Some((client, fit)) => (&mut **client, *fit), None => (&mut *owner, loadout)
                };
                kill_one(f,client,fit,instance,target).await;
            }
            assert!(instances::members(&f.resources.db, instance.site_id).await.unwrap().iter().find(|m| m.npc_id == target).unwrap().dead,
                "accepted weapon death, not body disappearance, commits the objective");
        }
        let states = instances::waves(&f.resources.db, instance.site_id).await.unwrap();
        assert!(states.iter().find(|state| state.key == wave.key).unwrap().cleared);
    }
    assert!(instances::is_complete(&f.resources.db, &instance.activity_id).await.unwrap());
    assert!(instances::members(&f.resources.db, instance.site_id).await.unwrap().iter().all(|m| m.dead));
    let after = ammunition(f, system, ship, loadout).await;
    assert!(after < before, "all-complete is backed by real ammunition consumption");
}

pub(super) async fn ammunition(f: &Fixture, system: i64, ship: i64, loadout: &weapons::Loadout) -> i64 {
    f.resources.world.flush_positions().await.unwrap();
    let modules: Vec<_> = loadout.weapons.iter().map(|weapon| weapon.0).collect();
    let loaded = f.resources.world.with(system, move |s| modules.iter().map(|id|
        s.loaded_effective(ship, *id).map_or(0, |(_, _, quantity, _)| quantity)).sum::<i64>()).await.unwrap();
    let ammunition = weapons::named(&f.resources.sde, super::loadout::AMMUNITION);
    let cargo = items::loading::load_items(&f.resources.db, items::loading::ItemQuery::Location(ship)).await.unwrap()
        .iter().filter(|item| item.type_id == ammunition).map(|item| item.quantity).sum::<i64>();
    loaded + cargo
}

pub(super) async fn assert_result(f: &Fixture, offer: &activities::Row, deltas: [i64;3]) {
    let result = activities::get(&f.resources.db, &offer.id).await.unwrap().unwrap();
    assert_eq!(result.owner_id, f.ids.characters[0], "last hitter never replaces the activity owner");
    assert_eq!(result.status, "completed");
    assert_eq!([result.development_delta, result.anarchy_delta, result.infomorph_delta], deltas);
    // A genuine duplicate Start is a consumer retry, not a fake completion call.
    let identity = Identity { char_id: offer.owner_id, ship_id: None, corp_id: f.ids.corps[0], station_id: None, system_id: Some(offer.system_id) };
    assert!(matches!(super::super::service::activities::start(super::super::resources(f), identity, initial::uuid(offer)).await,
        Err(super::super::service::activities::Error::Conflict)));
    let repeat = activities::get(&f.resources.db, &offer.id).await.unwrap().unwrap();
    assert_eq!((repeat.completed_at, repeat.development_delta, repeat.anarchy_delta, repeat.infomorph_delta),
        (result.completed_at, result.development_delta, result.anarchy_delta, result.infomorph_delta));
}

pub(super) async fn take_boss_loot(f: &Fixture, client: &mut crate::client::Client, instance: &instances::Instance) -> Vec<(i64,i64)> {
    let pin = crate::lua::retained_content("mercenary_activities", &instance.content_version).unwrap();
    let template = pin.mercenary_activities().unwrap().templates.iter().find(|t| t.dungeon_id == instance.template_id).unwrap();
    assert_eq!((template.boss_loot.type_id,template.boss_loot.quantity),(85746,1));
    let members = instances::members(&f.resources.db, instance.site_id).await.unwrap();
    let boss = members.iter().find(|m| m.type_id == template.boss_loot.npc_type).unwrap();
    let debris = items::persistent_debris::by_source(&f.resources.db, boss.npc_id).await.unwrap().expect("the committed boss wreck is durable");
    let loot = items::loading::load_items(&f.resources.db, items::loading::ItemQuery::Location(debris.root)).await.unwrap();
    assert_eq!(loot.iter().filter(|item| item.type_id == template.boss_loot.type_id).map(|item| item.quantity).sum::<i64>(), template.boss_loot.quantity);
    let ship = client.session.int("shipid").unwrap();
    native::call(client,"beyonce","CmdFollowBall",&[Value::Int(debris.root),Value::Float(0.0)],true,None,&Value::None).await.unwrap();
    super::loadout::propulsion(client,true).await;
    tokio::time::timeout(Duration::from_secs(45),async {
        loop {
            let reached=f.resources.world.with(instance.system_id,move |actor| {
                let hull=actor.sampled_ball(ship).unwrap();let root=actor.sampled_ball(debris.root).unwrap();
                crate::space::dist(hull.pos,root.pos)-f64::from(hull.radius)-f64::from(root.radius)<=1000.0
            }).await.unwrap();
            if reached {break;}
            assert!(f.resources.world.after(instance.system_id,100).await);
        }
    }).await.expect("ordinary movement must reach the real boss wreck transfer range");
    super::loadout::propulsion(client,false).await;
    // These area-private inventory helpers cannot be shared without widening
    // production visibility. Reuse the public broker and its actual binding.
    let binding = native::call(client, "invbroker", "GetInventoryFromId", &[Value::Int(ship)], false, None, &Value::None).await.unwrap();
    let Value::Callback(bytes) = binding else { panic!("real inventory binding") };
    let object = marshal::loads(bytes.as_bytes().unwrap()).unwrap().items().unwrap()[0].as_text().unwrap().into_owned();
    let params = client.bound[&object].1.clone();
    let ids: Vec<_> = loot.iter().map(|item| Value::Int(item.item_id)).collect();
    let kwargs = Value::dict([("flag", Value::Int(i64::from(infinity_core::consts::FLAG_CARGO)))]);
    native::call(client, crate::services::inventory::INVENTORY, "MultiAdd", &[Value::list(ids), Value::Int(debris.root)], true, Some(&params), &kwargs).await.unwrap();
    let mut receipt = Vec::new();
    for before in loot {
        let after = items::loading::load_items(&f.resources.db, items::loading::ItemQuery::Id(before.item_id)).await.unwrap().pop().unwrap();
        assert_eq!((after.owner_id, after.location_id, after.quantity), (client.session.int("charid").unwrap(), ship, before.quantity));
        receipt.push((after.item_id, after.quantity));
    }
    assert!(items::loading::load_items(&f.resources.db, items::loading::ItemQuery::Location(debris.root)).await.unwrap().is_empty());
    receipt
}

pub(super) async fn kill_one(f: &Fixture, client: &mut crate::client::Client, fit: &weapons::Loadout,
    instance: &instances::Instance, target: i64) {
    tokio::time::timeout(Duration::from_secs(10),async {
        while f.resources.world.ball(instance.system_id,target).await.is_none() {
            assert!(f.resources.world.after(instance.system_id,100).await);
        }
    }).await.expect("the required wave must really spawn its retained NPC identity");
    super::loadout::approach(f,client,fit,target).await;
    super::loadout::ready(client,fit).await;
    super::loadout::audit(f,instance.system_id,client.session.int("shipid").unwrap(),target,fit).await;
    weapons::kill(client,fit,target).await;
}

