//! Reconnect coverage through real commands, controller loss and cold restore.
use anyhow::{anyhow, ensure, Context, Result};
use marshal::Value;
use infinity_core::{consts::{*, dogma::*}, messages::{self, drones as text}};
use infinity_dogma::Key;
use crate::space::drone::DroneOrder;
use super::{fixture::Fixture, shared::{launch_args, wait_until}};

fn drone_type(f: &Fixture) -> i32 {
    f.sde.types.iter().find(|t| t.published == Some(true) && t.category_id == Some(CATEGORY_DRONE)
        && t.attribute(ATTR_DRONE_BANDWIDTH_USED).is_some_and(|v| v > 0.0)).expect("published drone").type_id
}

async fn prepare_ship(f: &Fixture, ty: i32) -> Result<()> {
    let bandwidth = f.sde.types.attribute(ty, ATTR_DRONE_BANDWIDTH_USED).context("selected drone bandwidth")?;
    f.set(f.ship, ATTR_DRONE_BANDWIDTH, 5.0 * bandwidth).await;
    f.set(f.ship, ATTR_DRONE_CAPACITY, 1_000_000.0).await;
    let fit = crate::services::fit::Fit::load_in_space(&f.db, &f.world, f.system, f.owner, f.ship).await
        .map_err(|error| anyhow!("drone ship fit: {error:?}"))?;
    ensure!(crate::services::tests::fixture::publish_fitting(&f.world, f.system, f.owner, f.ship, fit).await, "drone ship fit publication");
    Ok(())
}

async fn launch_one(f: &mut Fixture, ty: i32) -> Result<i64> {
    let id = f.drone(ty, 1, true).await;
    let response = f.call("ship", "LaunchDrones", &launch_args(id)).await.map_err(|e| anyhow!("launch: {e:?}"))?;
    ensure!(response == Value::Dict(vec![(Value::Int(id), Value::list([Value::Int(id)]))]), "launch refused: {response:?}");
    Ok(id)
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with real SDE"]
async fn reconnect_restores_control_after_loss() -> Result<()> {
    let mut f = Fixture::new().await;
    let mut result: Result<()> = Ok(());
    let panic = crate::tests::catch_scenario(async {
        result = async {
            let ty = drone_type(&f);
            super::fixture::train_drone(&f.db, &f.sde, &f.world, f.owner, ty).await;
            prepare_ship(&f, ty).await?;
            let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
            f.world.register_pilot(f.owner, tx);
            crate::services::effects::tests::fixture::gm_value(&mut f.client, f.ship, ATTR_CAPACITY, 1_000_000.0).await;
            let id = launch_one(&mut f, ty).await?;
            let (system, ship, owner) = (f.system, f.ship, f.owner);
            let material = f.sde.types.iter().find(|t| t.group_id == Some(GROUP_SALVAGED_MATERIALS)
                && t.published == Some(true)).expect("published material").type_id;
            let cargo: i64 = f.db.query_one("INSERT INTO game.items (type_id,owner_id,location_id,flag_id,quantity,singleton) VALUES ($1,$2,$3,$4,1,true) RETURNING item_id",
                &[&material, &owner, &id, &FLAG_CARGO]).await?.get("item_id");
            let damaged = f.world.with(system, move |s| {
                assert!(s.set_condition_fraction(id, 0.5));
                s.combat_condition_snapshot(id).unwrap().single().expect("ordinary drone").clone()
            }).await.context("system stopped")?;
            ensure!(f.world.with(system, move |s| s.drone_mark_carried(id, owner)).await.context("system stopped")?, "cargo marker not set");
            let generation = f.world.with(system, move |s| s.drone(id).unwrap().order_generation()).await.context("system stopped")?;
            f.world.with(system, move |s| s.drone_controller_lost(ship)).await.context("system stopped")?;
            let mut deleted = false;
            while let Ok((event, args)) = rx.try_recv() {
                ensure!(event != "OnDroneControlLost", "duplicate direct loss event");
                if event == "OnDroneStateChange" && args.get(1) == Some(&Value::None) && args.get(2) == Some(&Value::None) {
                    ensure!(args.first().and_then(Value::as_int) == Some(id) && args.get(3) == Some(&Value::Int(0)), "unexpected deletion row {args:?}");
                    deleted = true;
                }
            }
            let stale = f.world.with(system, move |s| s.with_combat_fit(id, |fit, _, _| fit.dogma.value(Key::Ship, ATTR_CAPACITY)))
                .await.context("system stopped")?.context("drone fit missing")?;
            // The current mothership's owner domain changes while control is
            // lost; the drone's resident copy must move to it on reconnect.
            crate::services::effects::tests::fixture::gm_value(&mut f.client, ship, ATTR_CAPACITY, 750_000.0).await;
            ensure!(f.world.with(system, |_| ()).await.is_some(), "system stopped");
            let truth = f.world.with(system, move |s| s.with_combat_fit(ship, |fit, _, _| fit.dogma.value(Key::Ship, ATTR_CAPACITY)))
                .await.context("system stopped")?.context("ship fit missing")?;
            ensure!(truth != stale, "mothership domain unchanged: {truth}");
            ensure!(deleted, "loss sent no deletion projection");
            let reconnect = f.call("entity", "CmdReconnectToDrones", &[Value::list([Value::Int(id)])]).await.map_err(|e| anyhow!("reconnect: {e:?}"))?;
            ensure!(reconnect == Value::Dict(vec![]), "reconnect refused: {reconnect:?}");
            let (controller, controller_owner, order, target, generation_now) = f.world.with(system, move |s| {
                let view = s.drone(id).unwrap();
                (view.controller(), view.controller_owner(), view.order(), view.target(), view.order_generation())
            }).await.context("system stopped")?;
            ensure!(controller == Some(ship) && controller_owner == Some(owner)
                && order == DroneOrder::Idle && target.is_none() && generation_now != generation,
                "reconnect did not rebind");
            let domain = f.world.with(system, move |s| s.with_combat_fit(id, |fit, _, _| fit.dogma.value(Key::Ship, ATTR_CAPACITY)))
                .await.context("system stopped")?.context("drone fit missing")?;
            ensure!(domain == truth, "stale mothership domain survived: {domain} vs {truth}");
            ensure!(!f.world.with(system, move |s| s.drone_current(id, generation)).await.context("system stopped")?, "old generation still current");
            ensure!(f.world.with(system, move |s| s.drone_carries_cargo(id)).await.context("system stopped")?, "carried marker lost");
            let snapshot = f.world.with(system, move |s| s.combat_condition_snapshot(id).unwrap().single().expect("ordinary drone").clone()).await.context("system stopped")?;
            ensure!(snapshot.now == damaged.now, "reconnect reset condition");
            let row = f.db.query_one("SELECT location_id,flag_id FROM game.items WHERE item_id=$1", &[&cargo]).await?;
            ensure!((row.get::<_, i64>("location_id"), row.get::<_, i32>("flag_id")) == (id, FLAG_CARGO), "cargo moved before delivery");
            // Rebinding an already-controlled own drone is a no-op.
            let noop = f.call("entity", "CmdReconnectToDrones", &[Value::list([Value::Int(id)])]).await.map_err(|e| anyhow!("reconnect: {e:?}"))?;
            ensure!(noop == Value::Dict(vec![]), "controlled no-op produced errors: {noop:?}");
            // Subsequent orders work on the rebound drone.
            let again = f.call("entity", "CmdReturnHome", &[Value::list([Value::Int(id)])]).await.map_err(|e| anyhow!("order: {e:?}"))?;
            ensure!(again == Value::Dict(vec![]), "subsequent order refused");
            ensure!(f.world.with(system, move |s| s.drone(id).is_some_and(|d| d.order() == DroneOrder::ReturnHome)).await.context("system stopped")?, "order not applied");
            // A second loss leaves the same gates: reconnect works again, and
            // the lost ReturnBay exception still returns the drone with cargo.
            f.world.with(system, move |s| s.drone_controller_lost(ship)).await.context("system stopped")?;
            let reconnect = f.call("entity", "CmdReconnectToDrones", &[Value::list([Value::Int(id)])]).await.map_err(|e| anyhow!("reconnect: {e:?}"))?;
            ensure!(reconnect == Value::Dict(vec![]), "second reconnect refused: {reconnect:?}");
            ensure!(f.world.with(system, move |s| s.drone(id).is_some_and(|d| d.controller() == Some(ship))).await.context("system stopped")?, "second reconnect did not rebind");
            f.world.with(system, move |s| s.drone_controller_lost(ship)).await.context("system stopped")?;
            let back = f.call("entity", "CmdReturnBay", &[Value::list([Value::Int(id)])]).await.map_err(|e| anyhow!("return: {e:?}"))?;
            ensure!(back == Value::Dict(vec![]), "lost return refused: {back:?}");
            wait_until(&f, "lost return", move |s| s.drone(id).is_none().then_some(())).await?;
            let row = f.db.query_one("SELECT owner_id,location_id,flag_id FROM game.items WHERE item_id=$1", &[&id]).await?;
            ensure!((row.get::<_, i64>("owner_id"), row.get::<_, i64>("location_id"), row.get::<_, i32>("flag_id")) == (owner, ship, FLAG_DRONE_BAY), "drone not back in bay");
            let row = f.db.query_one("SELECT location_id,flag_id FROM game.items WHERE item_id=$1", &[&cargo]).await?;
            ensure!((row.get::<_, i64>("location_id"), row.get::<_, i32>("flag_id")) == (ship, FLAG_CARGO), "carried cargo not delivered");
            Ok(())
        }.await;
    }).await;
    f.cleanup().await;
    if let Err(panic) = panic { std::panic::resume_unwind(panic); }
    result
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with real SDE"]
async fn reconnect_shares_quota_and_skips_ineligible() -> Result<()> {
    let mut f = Fixture::new().await;
    let mut result: Result<()> = Ok(());
    let panic = crate::tests::catch_scenario(async {
        result = async {
            let ty = drone_type(&f);
            super::fixture::train_drone(&f.db, &f.sde, &f.world, f.owner, ty).await;
            let role = f.db.query_one("SELECT role FROM game.accounts WHERE user_id=$1", &[&f.account]).await?.get::<_, i64>("role");
            ensure!(role == 0 && f.db.query("SELECT 1 FROM game.corporations WHERE corporation_id=1", &[]).await?.is_empty(),
                "fixture is not a plain NPC-corporation account");
            prepare_ship(&f, ty).await?;
            let (guest, _guest_ship) = f.add_pilot().await;
            let (system, ship, owner) = (f.system, f.ship, f.owner);
            // Cold restore puts own, foreign, hidden and unowned drones in scene.
            let own = infinity_storage::dao::items::creation::positioned(&f.db, ty, owner, system, [500.0, 0.0, 0.0]).await?;
            let foreign = infinity_storage::dao::items::creation::positioned(&f.db, ty, guest, system, [600.0, 0.0, 0.0]).await?;
            let unowned = infinity_storage::dao::items::creation::positioned(&f.db, ty, OWNER_UNOWNED, system, [700.0, 0.0, 0.0]).await?;
            // Farther than one destiny coarsest-cell edge plus a neighbour margin:
            // the ball sits in a different bubble and is hidden from the owner.
            let hidden = infinity_storage::dao::items::creation::positioned(&f.db, ty, owner, system, [20_000_000.0, 0.0, 0.0]).await?;
            let entries = crate::services::drones::inventory::restore_specs(&f.db, f.sde.clone(), system).await.map_err(|e| anyhow!("restore: {e:?}"))?;
            let effects = crate::services::drones::worker::effects(f.db.clone(), std::sync::Arc::downgrade(&f.world), system);
            f.world.with(system, move |s| for prepared in entries { s.restore_drone(prepared, effects.clone()); }).await.context("system stopped")?;
            ensure!(f.world.with(system, move |s| s.drone(own).is_some_and(|d| d.owner() == owner && d.controller().is_none())
                && s.drone(foreign).is_some_and(|d| d.owner() == guest)
                && s.drone(unowned).is_some_and(|d| d.owner() == OWNER_UNOWNED)
                && s.drone(hidden).is_some_and(|d| d.owner() == owner) && !s.visible_to(owner, hidden)).await.context("system stopped")?, "cold drones missing");
            // Ineligible ids are skipped without mutation or error rows.
            let ids = [foreign, hidden, unowned, i64::MAX];
            let skipped = f.call("entity", "CmdReconnectToDrones", &[Value::list(ids.iter().copied().map(Value::Int))]).await.map_err(|e| anyhow!("reconnect: {e:?}"))?;
            ensure!(skipped == Value::Dict(vec![]), "ineligible ids produced errors: {skipped:?}");
            ensure!(f.world.with(system, move |s| s.drone(foreign).is_some_and(|d| d.controller().is_none())
                && s.drone(hidden).is_some_and(|d| d.controller().is_none())
                && s.drone(unowned).is_some_and(|d| d.owner() == OWNER_UNOWNED)).await.context("system stopped")?, "ineligible drone rebound");
            // A pending reservation also counts against the active-count fold.
            let token = f.world.with(system, move |s| s.reserve_drone_launch(owner, ship, &[0.0; 5], 5.0, 1_000_000.0)).await.context("system stopped")?.context("count reservation refused")?;
            let refused = f.call("entity", "CmdReconnectToDrones", &[Value::list([Value::Int(own)])]).await.map_err(|e| anyhow!("reconnect: {e:?}"))?;
            let expected = Value::Dict(vec![(Value::str(messages::MSG_CUSTOM_NOTIFY), Value::dict([("notify", Value::unicode(text::MAX_ACTIVE_EXCEEDED))]))]);
            ensure!(refused == expected, "count refusal shape: {refused:?}");
            f.world.with(system, move |s| s.cancel_drone_launch(token)).await.context("system stopped")?;
            // A pending launch reservation counts in the shared bandwidth fold.
            let bandwidth = f.world.with(system, move |s| s.drone(own).unwrap().spec().bandwidth).await.context("system stopped")?;
            ensure!(bandwidth > 0.0, "drone spec has no bandwidth");
            crate::services::effects::tests::fixture::gm_value(&mut f.client, ship, ATTR_DRONE_BANDWIDTH, bandwidth * 1.5).await;
            ensure!(f.world.with(system, |_| ()).await.is_some(), "system stopped");
            let token = f.world.with(system, move |s| s.reserve_drone_launch(owner, ship, &[bandwidth], 5.0, bandwidth * 1.5)).await.context("system stopped")?.context("reservation refused")?;
            let refused = f.call("entity", "CmdReconnectToDrones", &[Value::list([Value::Int(own)])]).await.map_err(|e| anyhow!("reconnect: {e:?}"))?;
            let expected = Value::Dict(vec![(Value::str(messages::MSG_CUSTOM_NOTIFY), Value::dict([("notify", Value::unicode(text::BANDWIDTH_EXCEEDED))]))]);
            ensure!(refused == expected, "quota refusal shape: {refused:?}");
            ensure!(f.world.with(system, move |s| s.drone(own).is_some_and(|d| d.controller().is_none())).await.context("system stopped")?, "quota refusal still rebound");
            f.world.with(system, move |s| s.cancel_drone_launch(token)).await.context("system stopped")?;
            let rebound = f.call("entity", "CmdReconnectToDrones", &[Value::list([Value::Int(own)])]).await.map_err(|e| anyhow!("reconnect: {e:?}"))?;
            ensure!(rebound == Value::Dict(vec![]), "cold reconnect refused: {rebound:?}");
            ensure!(f.world.with(system, move |s| s.drone(own).is_some_and(|d| d.controller() == Some(ship) && d.order() == DroneOrder::Idle)).await.context("system stopped")?, "cold drone not rebound");
            f.world.with(system, move |s| s.drone_controller_lost(ship)).await.context("system stopped")?;
            // A claimed contact is busy: reconnect must not steal the return.
            let guard = infinity_economy::market::lock().await;
            ensure!(f.world.with(system, move |s| s.drone_order(own, owner, ship, DroneOrder::ReturnBay)).await.context("system stopped")?, "lost return refused");
            tokio::time::timeout(std::time::Duration::from_secs(30), async {
                loop {
                    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                    let accepted = f.world.with(system, move |s| s.drone_order(own, owner, ship, DroneOrder::ReturnBay)).await.context("system stopped")?;
                    if !accepted { return Ok::<(), anyhow::Error>(()); }
                }
            }).await.context("contact claim not observed")??;
            let busy = f.call("entity", "CmdReconnectToDrones", &[Value::list([Value::Int(own)])]).await.map_err(|e| anyhow!("reconnect: {e:?}"))?;
            ensure!(busy == Value::Dict(vec![]), "busy drone produced errors: {busy:?}");
            ensure!(f.world.with(system, move |s| s.drone(own).is_some_and(|d| d.controller().is_none())).await.context("system stopped")?, "claimed return stolen");
            drop(guard);
            wait_until(&f, "claimed return", move |s| s.drone(own).is_none().then_some(())).await?;
            let row = f.db.query_one("SELECT owner_id,location_id FROM game.items WHERE item_id=$1", &[&own]).await?;
            ensure!((row.get::<_, i64>("owner_id"), row.get::<_, i64>("location_id")) == (owner, ship), "claimed return lost");
            Ok(())
        }.await;
    }).await;
    f.cleanup().await;
    if let Err(panic) = panic { std::panic::resume_unwind(panic); }
    result
}
