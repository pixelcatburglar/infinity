//! Real aggression RPC, pending expiry and accepted/refused player fire.
use crate::client::Client;
use crate::services::tests::{self, fixture};
#[cfg(feature = "tests-combat")]
use crate::services::tests::organization_capture;
use infinity_service::call::{Call, CallResult};
#[cfg(feature = "tests-combat")]
use infinity_core::consts::ROLE_DIRECTOR;
use marshal::Value;

pub(super) async fn rpc(c: &mut Client, service: &str, method: &str, bound: Option<i64>, args: &[Value]) -> CallResult {
    let kwargs = Value::dict::<&str>([]);
    let binding = bound.map(Value::Int);
    let result = crate::services::dispatch(c, &Call { request: None, service, method, args, kwargs: &kwargs, bound: binding.is_some(), bind_params: binding.as_ref() }).await?;
    Ok(marshal::loads(&marshal::dumps(&result)).unwrap())
}

pub(super) fn row_field<'a>(row: &'a Value, name: &str) -> &'a Value {
    let Value::Instance(_, fields) = row else { panic!("expected public corporation Row"); };
    let header = fields.get("header").unwrap().items().unwrap();
    let index = header.iter().position(|field| field.as_bytes() == Some(name.as_bytes())).unwrap();
    &fields.get("line").unwrap().items().unwrap()[index]
}

#[cfg(feature = "tests-combat")]
fn assert_safety_refusal(result: Result<f64, infinity_service::call::CallError>) {
    assert!(matches!(result, Err(infinity_service::call::CallError::User { msg, dict })
        if msg == infinity_core::messages::MSG_CUSTOM_NOTIFY
            && dict == vec![("notify".into(), Value::unicode(infinity_core::messages::crimewatch::SAFETY_PREVENTS_ACTION))]),
        "friendly-fire prohibition must refuse for confirmed full safety, not unavailable legal inputs");
}

#[cfg(feature = "tests-combat")]
#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL; run exact in its own process for shortened configured wait"]
async fn pending_settings_control_actual_fire_and_live_authority() {
    use crate::services::{effects::{tests::fixture::{admit, ball}, aoe::DamageApplication}, combat::damage::area::apply_area_damage_in_actor, crimewatch::control::{self, SafetyLevel}};
    // Exercise the production configuration boundary, not a clock or schedule-row override.
    let mut config = infinity_config::game::GameConfig::default();
    config.corporations.friendly_fire_delay_secs = 3;
    crate::tests::init_config_with(config);
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let ceo = fixture::create(&db).await.unwrap();
    let member = fixture::create(&db).await.unwrap();
    let fresh_target = fixture::create(&db).await.unwrap();
    let corp = fixture::create_corporation(&db, ceo.character, 1).await.unwrap();
    infinity_storage::dao::corporations::shares::initialize(&db, corp, 1000).await.unwrap();
    db.execute("UPDATE game.corporations SET member_limit=100 WHERE corporation_id=$1", &[&corp]).await.unwrap();
    for (character, roles) in [(ceo.character, ROLE_DIRECTOR), (member.character, 0), (fresh_target.character, 0)] {
        fixture::assign_corporation(&db, character, corp, roles).await.unwrap();
    }
    let (mut c, _peer) = tests::client(db.clone(), ceo.character).await;
    c.session.apply(vec![("corpid", Value::Int(corp))]);
    let world = c.world.clone();
    let result = crate::tests::catch_scenario(async {
        fixture::organization_content(&db, &c.sde, &world).await;
        let system = c.sde.map.systems().find(|s| s.security.is_some_and(|v| v >= 0.5)).unwrap().solar_system_id;
        let hull = c.sde.types.iter().find(|t| t.category_id == Some(infinity_core::consts::CATEGORY_SHIP) && t.published == Some(true)).unwrap().type_id;
        let weapon = c.sde.types.iter().find(|kind| kind.published == Some(true)
            && kind.category_id == Some(infinity_core::consts::CATEGORY_MODULE)
            && kind.effects().iter().any(|effect| effect.effect_id == infinity_core::consts::dogma::EFFECT_EMP_WAVE)).unwrap().type_id;
        let mut ships = Vec::new();
        for (index, person) in [ceo, member, fresh_target].into_iter().enumerate() {
            let ship = infinity_storage::dao::items::creation::positioned(&db, hull, person.character, system, [index as f64 * 100.0, 0.0, 0.0]).await.unwrap();
            let mut entity = ball(ship, hull, person.character, Some(person.character), index as f64 * 100.0);
            entity.corp_id = corp;
            admit(&db, &world, system, entity).await;
            ships.push(ship);
        }
        fixture::bind_cold(&world, system, hull, &[
            (ceo.character, ships[0]), (member.character, ships[1]), (fresh_target.character, ships[2]),
        ]).await;
        control::set_safety(&db, &world, ceo.character, SafetyLevel::Full).await.unwrap();
        let shoot = |target| {
            let (world, db, source) = (world.clone(), db.clone(), ships[0]);
            async move {
                let sde = world.sde().clone();
                let outcome = world.with(system, move |s| {
                    let facts = s.prepare_combat_source(source, None, Some(i64::from(infinity_core::consts::dogma::EFFECT_EMP_WAVE)), Some(weapon),
                        infinity_service::facts::FactOrigin::Natural, crate::space::targeting::next_generation(), 1, 1, |_| true).unwrap();
                    let pilot = s.ball(target).unwrap().char_id;
                    let membership = s.combat_membership_generation(target);
                    let mut victims = vec![(target, pilot, membership, false, Some((target, 0.0)))];
                    let completion = apply_area_damage_in_actor(s, &db, system, weapon, &mut victims,
                        DamageApplication::Fixed([1.0, 0.0, 0.0, 0.0]), facts, &sde, true);
                    if !completion.attempt_finished { s.finish_combat_attempt(&facts); }
                    match completion.fatal {
                        Some(error) => Err(error),
                        None => Ok((completion.receipts, completion.first_error, victims[0].4.expect("area hit report").1)),
                    }
                }).await.unwrap()?;
                for receipt in outcome.0 { receipt.await.unwrap()?; }
                if let Some(error) = outcome.1 { return Err(error); }
                Ok::<_, infinity_service::call::CallError>(outcome.2)
            }
        };
        assert_safety_refusal(shoot(ships[1]).await);
        let scheduled = rpc(&mut c, "corpRegistry", "RegisterNewAggressionSettings", Some(corp), &[Value::Bool(true)]).await.unwrap();
        let state = infinity_storage::dao::corporations::aggression::get(&db, corp).await.unwrap().unwrap();
        let deadline = state.change_after.unwrap();
        assert!(!state.effective(deadline));
        assert!(state.has_pending(deadline));
        assert!(state.effective(deadline + 1));
        assert_eq!(scheduled, rpc(&mut c, "corpmgr", "GetAggressionSettings", None, &[Value::Int(corp)]).await.unwrap());
        assert_eq!(scheduled, rpc(&mut c, "corpRegistry", "GetAggressionSettings", Some(corp), &[]).await.unwrap());
        let public = rpc(&mut c, "corpmgr", "GetPublicInfo", None, &[Value::Int(corp)]).await.unwrap();
        assert_eq!(row_field(&public, "friendlyFire"), &Value::Bool(false));
        assert_eq!(row_field(&public, "aggressionSettings"), &scheduled);
        let set = Value::Reduce { data: Box::new(Value::tuple([Value::global("__builtin__.set"), Value::tuple([Value::list([Value::Int(corp)])])])), list: Vec::new(), dict: Vec::new() };
        assert_eq!(rpc(&mut c, "corpmgr", "GetAggressionSettingsForCorps", None, &[set]).await.unwrap(), Value::Dict(vec![(Value::Int(corp), scheduled.clone())]));
        organization_capture::record("friendly_fire_flow", "aggression-settings", &scheduled, serde_json::json!({"charid":ceo.character,"corpid":corp}), serde_json::json!({"time":deadline,"legal":false,"pending":true,"next":deadline}), None);
        assert!(rpc(&mut c, "corpRegistry", "RegisterNewAggressionSettings", Some(corp), &[Value::Bool(false)]).await.is_err());
        assert_safety_refusal(shoot(ships[1]).await);
        tokio::time::sleep(std::time::Duration::from_millis(3100)).await;
        assert!(shoot(ships[1]).await.unwrap() > 0.0);
        assert!(control::snapshot(&db, ceo.character).await.unwrap().criminal.is_none());
        assert!(state.effective(infinity_core::time::filetime_now()));
        let public = rpc(&mut c, "corpmgr", "GetPublicInfo", None, &[Value::Int(corp)]).await.unwrap();
        assert_eq!(row_field(&public, "friendlyFire"), &Value::Bool(true));
        rpc(&mut c, "corpRegistry", "RegisterNewAggressionSettings", Some(corp), &[Value::Bool(false)]).await.unwrap();
        assert!(shoot(ships[1]).await.unwrap() > 0.0, "pending disable retains legal fire");
        tokio::time::sleep(std::time::Duration::from_millis(3100)).await;
        assert_safety_refusal(shoot(ships[2]).await);
        c.session.apply(vec![("charid", Value::Int(member.character))]);
        assert!(rpc(&mut c, "corpRegistry", "RegisterNewAggressionSettings", Some(corp), &[Value::Bool(true)]).await.is_err());
        for ship in ships { world.remove_ball(system, ship).await; }
        world.flush_positions().await.unwrap();
    }).await;
    fixture::cleanup_corporation(&db, corp, &[ceo.character, member.character, fresh_target.character], 0).await.unwrap();
    for person in [ceo, member, fresh_target] { fixture::cleanup(&db, person).await.unwrap(); }
    if let Err(panic) = result { std::panic::resume_unwind(panic); }
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL and external flock"]
async fn npc_settings_are_real_disabled_objects_and_never_writable() {
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let pilot = fixture::create(&db).await.unwrap();
    let result = crate::tests::catch_scenario(async {
        let (mut c, _peer) = tests::client(db.clone(), pilot.character).await;
        fixture::organization_content(&db, &c.sde, &c.world).await;
        let npc = c.sde.npc_corporations.iter().next().unwrap().corporation_id;
        fixture::assign_corporation(&db, pilot.character, npc, 0).await.unwrap();
        c.session.apply(vec![("corpid", Value::Int(npc))]);
        let settings = rpc(&mut c, "corpRegistry", "GetAggressionSettings", Some(npc), &[]).await.unwrap();
        assert_eq!(settings, Value::instance("crimewatch.corp_aggression.settings.AggressionSettings", [("_enableAfter", Value::None), ("_disableAfter", Value::Int(0))]));
        assert_eq!(rpc(&mut c, "corpmgr", "GetAggressionSettings", None, &[Value::Int(npc)]).await.unwrap(), settings);
        assert!(rpc(&mut c, "corpRegistry", "RegisterNewAggressionSettings", Some(npc), &[Value::Bool(true)]).await.is_err());
        assert!(infinity_storage::dao::corporations::aggression::get(&db, npc).await.unwrap().is_none());
        assert!(rpc(&mut c, "corpmgr", "GetAggressionSettings", None, &[Value::Int(i64::MAX)]).await.is_err());
    }).await;
    fixture::cleanup(&db, pilot).await.unwrap();
    if let Err(panic) = result { std::panic::resume_unwind(panic); }
}
