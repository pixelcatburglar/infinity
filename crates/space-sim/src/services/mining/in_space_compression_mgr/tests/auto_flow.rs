//! Real module activation and explicit preference RPC conversion, with an
//! independent pre-action oracle. Marshal evidence is root dispatch, not TCP.
use super::*;
use infinity_core::{consts::dogma::*, messages};
use crate::services::{fit::Fit, tests::journal::{self, Capture, plan_call, scalar}};
use serde_json::{json, Value as Json};

const EXACT: &str = "services::mining::in_space_compression_mgr::tests::auto_flow::auto_compression_switch_and_delivery";

fn notification(item: i64, ty: i32, owner: i64, location: i64, quantity: i64, column: i64, old: i64) -> Json {
    json!({"type":"tuple","items":[{"type":"item-row","fields":{
        "itemID":scalar("int",json!(item)),"typeID":scalar("int",json!(ty)),
        "ownerID":scalar("int",json!(owner)),"locationID":scalar("int",json!(location)),
        "flagID":scalar("int",json!(FLAG_CARGO)),"quantity":scalar("int",json!(quantity))}},
        {"type":"dict","items":[[scalar("int",json!(column)),scalar("int",json!(old))]]},{"type":"none"}]})
}

async fn state(f: &Fixture, source_type: i32, output: i64, module: i64) -> Json {
    let raw: i64 = load_items(&f.db, &f.sde, ItemQuery::Location(f.ship)).await.unwrap().iter()
        .filter(|row| row.type_id == source_type).map(|row| row.quantity).sum();
    let compressed = item(&f.db, &f.sde, output).await.unwrap().unwrap().quantity;
    let (ship, system) = (f.ship, f.system);
    let enabled = f.world.with(system, move |s| s.auto_compression_enabled(ship, module)).await.unwrap();
    json!({"raw":raw,"compressed":compressed,"enabled":enabled})
}

async fn deliver_cycle(f: &Fixture, volume: f64, miner: i64, miner_type: i32, miner_flag: i32, rock: i64) {
    let fit = Fit::load_in_space(&f.db, &f.world, f.system, f.owner, f.ship).await.unwrap();
    let inputs = crate::services::effects::parameters::MiningInputs {
        range: 10_000.0, values: [volume, 0.0, 0.0, 0.0, 0.0],
        destination: inventory::hold_storage::HoldCapacity::capture(&fit, FLAG_CARGO).map(|capacity| Some((capacity.flag(), capacity))),
    };
    let result = crate::services::mining::extract(&f.db, &f.world, &f.client.notify_tx,
        f.owner, f.ship, f.system, inputs, miner, miner_type, miner_flag, rock).await.unwrap();
    assert_eq!(result.outcome, Some(crate::lua::events::ModuleCycleOutcome::Completed));
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with real SDE"]
async fn auto_compression_switch_and_delivery() -> anyhow::Result<()> {
    let mut f = Fixture::new().await;
    let mut mined_rock = None;
    let mut result: anyhow::Result<()> = Ok(());
    let scenario = crate::tests::catch_scenario(async {
        result = async {
        let (module_type, flag, source_type, output_type) = f.sde.types.iter().find_map(|module| {
            if module.published != Some(true) || !module.effects().iter().any(|effect| effect.effect_id == EFFECT_INDUSTRIAL_ITEM_COMPRESSION) { return None; }
            let list = module.attribute(ATTR_COMPRESSIBLE_ITEMS_TYPE_LIST)? as i64;
            let (_, _, flag) = crate::services::effects::fitting::rack(&f.sde.types, module.type_id)?;
            f.sde.compression.pairs().find_map(|(raw, output)| {
                let ty = f.sde.types.get(raw)?;
                f.sde.typelists.contains(list, raw, ty.group_id, ty.category_id).then_some((module.type_id, flag, raw, output))
            })
        }).context("published compressor and mapped resource")?;
        infinity_storage::dao::items::creation::fitted_items(&f.db, f.ship, f.owner, &[(module_type, flag, 1)]).await?;
        let module = load_items(&f.db, &f.sde, ItemQuery::LocationFlags(f.ship, &[flag])).await.map_err(|e| anyhow!("module: {e:?}"))?.into_iter().find(|row| row.type_id == module_type).context("fitted compressor")?.item_id;
        let duration = f.sde.dogma.effect(EFFECT_INDUSTRIAL_ITEM_COMPRESSION).and_then(|effect| effect.duration_attribute_id).context("compressor duration")?;
        for (attr, value) in [(ATTR_ACTIVATION_REQUIRES_ACTIVE_INDUSTRIAL_CORE, 0.0), (ATTR_CAPACITOR_NEED, 0.0), (duration, 120_000.0)] { f.set(module, attr, value).await; }
        for attr in [ATTR_CAPACITOR_CAPACITY, ATTR_CPU_OUTPUT, ATTR_POWER_OUTPUT, ATTR_CAPACITY] { f.set(f.ship, attr, 1.0e12).await; }
        let source = stack(&f, source_type, f.owner, f.ship, FLAG_CARGO, 3).await?;
        let output = stack(&f, output_type, f.owner, f.ship, FLAG_CARGO, 5).await?;
        let miner_type = f.sde.types.iter().find(|ty| ty.published == Some(true)
            && ty.effects().iter().any(|effect| effect.effect_id == EFFECT_MINING_LASER))
            .context("published mining laser")?.type_id;
        let miner_flag = if flag == infinity_core::consts::FLAG_HI_SLOT_FIRST { flag + 1 } else { infinity_core::consts::FLAG_HI_SLOT_FIRST };
        infinity_storage::dao::items::creation::fitted_items(&f.db, f.ship, f.owner, &[(miner_type, miner_flag, 1)]).await?;
        let miner = load_items(&f.db, &f.sde, ItemQuery::LocationFlags(f.ship, &[miner_flag])).await.unwrap().into_iter().find(|row| row.type_id == miner_type).context("fitted miner")?.item_id;
        let volume = f.sde.types.get(source_type).and_then(|ty| ty.volume).context("raw resource volume")?;
        let rock = infinity_storage::dao::asteroids::insert_batch(&f.db, f.system, &[infinity_storage::dao::asteroids::NewAsteroid {
            field: f.system, type_id: source_type, quantity: 10, radius: 1.0, pos: [0.0; 3],
        }]).await?[0].id;
        mined_rock = Some(rock);
        crate::services::mining::tests::publish_fixture(&f.db, &f.world, f.system, f.system).await;
        let fit = Fit::load(&f.db, f.sde.clone(), f.owner, f.ship).await.map_err(|e| anyhow!("fit: {e:?}"))?;
        let condition = crate::services::combat::prepare_condition_with_fit(&f.db, f.ship, &fit.dogma).await.map_err(|e| anyhow!("condition: {e:?}"))?;
        let (ship, system, owner) = (f.ship, f.system, f.owner);
        f.world.with(system, move |s| s.install_condition(ship, condition.into_condition(), fit)).await.context("actor")?;
        let effect_name = f.sde.dogma.effect(EFFECT_INDUSTRIAL_ITEM_COMPRESSION).and_then(|effect| effect.name.clone()).context("compression effect name")?;
        let mut plan = Vec::new();
        let none = json!({"type":"none"});
        plan_call(&mut plan,"enable-before-activation",owner,"inSpaceCompressionMgr","SetAutoCompressionEnabled",json!([module,true]),none.clone());
        plan.push(json!({"id":"armed","kind":"state","observed":{"raw":3,"compressed":5,"enabled":true}}));
        plan_call(&mut plan,"activate",owner,"dogmaIM","Activate",json!([module,effect_name,null,0]),none.clone());
        plan_call(&mut plan,"convert-stock",owner,"inSpaceCompressionMgr","SetAutoCompressionEnabled",json!([module,true]),none.clone());
        for (id, expected) in [
            ("source-removed",notification(source,source_type,owner,LOCATION_JUNKYARD,3,IX_LOCATION_ID,ship)),
            ("output-merged",notification(output,output_type,owner,ship,8,IX_STACK_SIZE,5)),
        ] { plan.push(json!({"id":id,"kind":"notification","stream":owner.to_string(),"service":"OnItemChange","expected":expected})); }
        plan.push(json!({"id":"converted","kind":"state","observed":{"raw":0,"compressed":8,"enabled":true}}));
        plan.push(json!({"id":"enabled-delivery","kind":"state","observed":{"raw":0,"compressed":9,"enabled":true}}));
        plan_call(&mut plan,"disable",owner,"inSpaceCompressionMgr","SetAutoCompressionEnabled",json!([module,false]),none.clone());
        let refusal = |text| json!({"type":"error","message":messages::MSG_CUSTOM_NOTIFY,"params":{"type":"dict","items":[[scalar("text",json!("notify")),scalar("unicode",json!(text))]]}});
        plan_call(&mut plan,"invalid-module",owner,"inSpaceCompressionMgr","SetAutoCompressionEnabled",json!([ship,true]),refusal(msg::COMPRESSION_AUTO_MODULE));
        plan_call(&mut plan,"docked",owner,"inSpaceCompressionMgr","SetAutoCompressionEnabled",json!([module,true]),refusal(msg::COMPRESSION_CONTEXT));
        plan.push(json!({"id":"disabled-and-refused","kind":"state","observed":{"raw":1,"compressed":9,"enabled":false}}));
        let mut capture = Capture::freeze(journal::AUTO_COMPRESSION_CRATES,"auto-compression",EXACT,plan);
        capture.call(&mut f.client,"enable-before-activation","inSpaceCompressionMgr","SetAutoCompressionEnabled",&[Value::Int(module),Value::Bool(true)],None).await.map_err(|e| anyhow!("enable: {e:?}"))?;
        capture.state("armed",state(&f,source_type,output,module).await);
        capture.call(&mut f.client,"activate","dogmaIM","Activate",&[Value::Int(module),Value::str(&effect_name),Value::None,Value::Int(0)],None).await.map_err(|e| anyhow!("activate: {e:?}"))?;
        let mut active = false;
        for _ in 0..30 {
            if f.world.with(system,move |s| s.compressor_module_active(ship,module)).await == Some(true) { active = true; break; }
            ensure!(f.world.after(system,100).await,"actor stopped during activation");
        }
        ensure!(active,"real compressor activation did not start");
        let start = f.client.outbox.len();
        capture.call(&mut f.client,"convert-stock","inSpaceCompressionMgr","SetAutoCompressionEnabled",&[Value::Int(module),Value::Bool(true)],None).await.map_err(|e| anyhow!("stock conversion: {e:?}"))?;
        let notices: Vec<Vec<Value>> = f.client.outbox[start..].iter().filter_map(|packet| {
            let infinity_wire::macho::Address::Broadcast { broadcast_id, .. } = &packet.destination else { return None };
            if broadcast_id.as_text().as_deref() != Some("OnItemChange") { return None; }
            let envelope = packet.body.first()?.items()?;
            let payload = marshal::loads(envelope.get(1)?.as_bytes()?).unwrap();
            let fields = payload.items().unwrap();
            assert_eq!(fields[0].as_int(), Some(1));
            Some(fields[1].items().unwrap().to_vec())
        }).collect();
        ensure!(notices.len() == 2,"expected one source removal and one merged output notification");
        for ((id, column, old), args) in [("source-removed",IX_LOCATION_ID,ship),("output-merged",IX_STACK_SIZE,5)].into_iter().zip(&notices) {
            ensure!(args.len() == 3 && args[2] == Value::None,"OnItemChange requires (item,change,location)");
            ensure!(args[1] == infinity_service::items::item_change_dict([(column,Value::Int(old))]),"wrong old inventory value");
            capture.notification(id,owner,"OnItemChange",args);
        }
        capture.state("converted",state(&f,source_type,output,module).await);
        deliver_cycle(&f,volume,miner,miner_type,miner_flag,rock).await;
        capture.state("enabled-delivery",state(&f,source_type,output,module).await);
        capture.call(&mut f.client,"disable","inSpaceCompressionMgr","SetAutoCompressionEnabled",&[Value::Int(module),Value::Bool(false)],None).await.map_err(|e| anyhow!("disable: {e:?}"))?;
        deliver_cycle(&f,volume,miner,miner_type,miner_flag,rock).await;
        let ledger = crate::dao::mining_ledger::list(&f.db, owner, i64::MIN, i64::MAX).await?;
        ensure!(ledger.len() == 2 && ledger.iter().all(|row| row.type_id == source_type && row.quantity == 1), "compression changed the raw mining ledger facts");
        ensure!(capture.call(&mut f.client,"invalid-module","inSpaceCompressionMgr","SetAutoCompressionEnabled",&[Value::Int(ship),Value::Bool(true)],None).await.is_err(),"hull is not a fitted compression module");
        f.client.session.apply(vec![("stationid",Value::Int(1))]);
        ensure!(capture.call(&mut f.client,"docked","inSpaceCompressionMgr","SetAutoCompressionEnabled",&[Value::Int(module),Value::Bool(true)],None).await.is_err(),"docked preference accepted");
        f.client.session.apply(vec![("stationid",Value::None)]);
        capture.state("disabled-and-refused",state(&f,source_type,output,module).await);
        capture.finish();
        for enabled in [Value::Int(2),Value::str("true"),Value::None] {
            ensure!(rpc(&mut f,"SetAutoCompressionEnabled",&[Value::Int(module),enabled]).await.is_err(),"malformed preference accepted");
        }
        Ok(())
        }.await;
    }).await;
    crate::services::combat::reset(&f.client);
    let cleanup_result: anyhow::Result<()> = async {
        if let Some(rock) = mined_rock {
            f.world.remove_ball(f.system, rock).await;
            f.db.execute("DELETE FROM game.asteroids WHERE asteroid_id=$1 AND system_id=$2", &[&rock,&f.system]).await?;
            f.db.execute("DELETE FROM game.asteroid_fields WHERE field_id=$1 AND system_id=$1", &[&f.system]).await?;
        }
        Ok(())
    }.await;
    f.cleanup().await;
    scenario.unwrap();
    cleanup_result?;
    result
}
