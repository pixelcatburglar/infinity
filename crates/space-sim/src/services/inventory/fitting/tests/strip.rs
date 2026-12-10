//! StripFitting through the real bound `invInventory` dispatch: ordinary
//! modules and loaded charges return to the same hangar while rigs,
//! subsystems, cargo, weapon-bank rows, pending reload refunds, insurance and
//! hull damage survive correctly. Idempotent repeats.
//! Requires `INFINITY_TEST_DATABASE_URL` pointing to a dedicated SDE database.

use crate::services::inventory::inv_inventory::tests::{insert_fitted, insert_hangar, insert_ship, item_row, rpc, station_cleanup, station_setup};
use crate::services::tests::fixture;
use infinity_service::call::CallError;
use infinity_core::consts::{CATEGORY_CHARGE, CATEGORY_MODULE, CATEGORY_SHIP, CATEGORY_SUBSYSTEM, FLAG_CARGO, FLAG_HANGAR, FLAG_HI_SLOT_FIRST, FLAG_RIG_FIRST, FLAG_SUBSYSTEM_FIRST};
use infinity_core::consts::dogma::{ATTR_CAPACITY, ATTR_HI_SLOTS, ATTR_HULL_DAMAGE, EFFECT_HI_POWER, EFFECT_RIG_SLOT};
use marshal::Value;

fn ship_type(sde: &infinity_sde::Sde) -> i32 {
    sde.types.iter().find(|t| t.published == Some(true) && t.category_id == Some(CATEGORY_SHIP)
        && t.fit_attribute(ATTR_HI_SLOTS).is_some_and(|v| v > 0.0)
        && t.fit_attribute(ATTR_CAPACITY).is_some_and(|v| v.is_finite() && v > 0.0))
        .expect("published ship with a hi slot").type_id
}

fn module_type(sde: &infinity_sde::Sde) -> i32 {
    sde.types.iter().find(|t| t.published == Some(true) && t.category_id == Some(CATEGORY_MODULE)
        && sde.types.effects(t.type_id).iter().any(|e| e.effect_id == EFFECT_HI_POWER))
        .expect("published hi module").type_id
}

fn rig_type(sde: &infinity_sde::Sde) -> i32 {
    sde.types.iter().find(|t| t.published == Some(true) && t.category_id == Some(CATEGORY_MODULE)
        && sde.types.effects(t.type_id).iter().any(|e| e.effect_id == EFFECT_RIG_SLOT))
        .expect("published rig").type_id
}

fn subsystem_type(sde: &infinity_sde::Sde) -> Option<i32> {
    sde.types.iter().find(|t| t.published == Some(true) && t.category_id == Some(CATEGORY_SUBSYSTEM))
        .map(|t| t.type_id)
}

fn charge_type(sde: &infinity_sde::Sde) -> i32 {
    sde.types.iter().find(|t| t.published == Some(true) && t.category_id == Some(CATEGORY_CHARGE))
        .expect("published charge").type_id
}

#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL pointing to a dedicated database with SDE"]
async fn strip_returns_modules_and_charges_keeps_rigs_cargo_and_hull_state() {
    let mut f = station_setup().await;
    let result = crate::tests::catch_scenario(async {
        let ship_type = ship_type(&f.sde);
        let module_type = module_type(&f.sde);
        let rig_type = rig_type(&f.sde);
        let charge_type = charge_type(&f.sde);
        // Active target: the selected ship; inactive target: a second hangar ship.
        let active = insert_ship(&mut f, ship_type, true).await;
        let inactive = insert_ship(&mut f, ship_type, false).await;
        // A real weapon bank: master and slave modules linked in game.weapon_banks.
        let master = insert_fitted(&f, active, module_type, FLAG_HI_SLOT_FIRST, true).await;
        let slave = insert_fitted(&f, active, module_type, FLAG_HI_SLOT_FIRST + 1, true).await;
        infinity_storage::dao::items::combat::move_bank(&f.db, active, master, slave).await.expect("link bank");
        let rig = insert_fitted(&f, active, rig_type, FLAG_RIG_FIRST, false).await;
        // A fitted subsystem is not a strip target: it keeps the hull's layout.
        let mut subsystem = None;
        if let Some(ty) = subsystem_type(&f.sde) {
            let item = infinity_storage::dao::items::transfers::insert(&f.db, ty, f.owner, active, FLAG_SUBSYSTEM_FIRST, 1).await.expect("subsystem");
            f.db.execute("UPDATE game.items SET singleton = true WHERE item_id = $1", &[&item]).await.expect("subsystem singleton");
            subsystem = Some(item);
        }
        let cargo = insert_hangar(&f, module_type, 1, true).await;
        // Move a spare module into the ship's hold so the strip must leave it.
        f.db.execute("UPDATE game.items SET location_id = $2, flag_id = $3 WHERE item_id = $1", &[&cargo, &active, &FLAG_CARGO]).await.expect("cargo in hold");
        assert!(infinity_storage::dao::items::combat::apply_loads(&f.db, active, &[(master, FLAG_HI_SLOT_FIRST, charge_type, 7, 0, None)]).await.expect("loaded charge"));
        // One pending reload refund sourced from the station hangar returns there.
        infinity_storage::dao::items::pending_reloads::insert(&f.db, f.owner, active, master, FLAG_HI_SLOT_FIRST, charge_type, 3, FLAG_HANGAR, f.station, None).await.expect("pending reload");
        infinity_storage::dao::insurance::insure(&f.db, active, f.owner, ship_type, 0.7, infinity_core::time::filetime_now(), infinity_core::time::filetime_now() + 1).await.expect("insurance");
        // Real hull damage on the assembled hull.
        assert!(infinity_storage::dao::items::dogma::set_override(&f.db, active, ATTR_HULL_DAMAGE, 123.0).await.expect("hull damage"));

        let inactive_module = insert_fitted(&f, inactive, module_type, FLAG_HI_SLOT_FIRST, false).await;

        // Strip the inactive bound ship first: bound object, not the active ship.
        rpc(&mut f.client, inactive, "StripFitting", &[]).await.expect("inactive strip");
        let (location, flag, _, _, _) = item_row(&f.db, inactive_module).await;
        assert_eq!((location, flag), (f.station, FLAG_HANGAR));

        // The active bound ship keeps its hull state and returns its fitting set.
        let before_insurance = infinity_storage::dao::insurance::contract(&f.db, active).await.expect("insurance read").expect("insured");
        rpc(&mut f.client, active, "StripFitting", &[]).await.expect("strip");
        for id in [master, slave] {
            let (location, flag_id, _, _, online) = item_row(&f.db, id).await;
            assert_eq!((location, flag_id, online), (f.station, FLAG_HANGAR, false),
                "bank member {id} must land in the hangar offline");
        }
        assert!(f.db.query("SELECT master_id FROM game.weapon_banks WHERE ship_id = $1", &[&active]).await.expect("banks").is_empty(),
            "the dissolved bank leaves no rows");
        let (location, flag, _, _, _) = item_row(&f.db, rig).await;
        assert_eq!((location, flag), (active, FLAG_RIG_FIRST), "the rig stays fitted");
        if let Some(sub) = subsystem {
            let (location, flag, _, _, _) = item_row(&f.db, sub).await;
            assert_eq!((location, flag), (active, FLAG_SUBSYSTEM_FIRST), "a subsystem stays fitted through a strip");
        }
        let (location, flag, _, _, _) = item_row(&f.db, cargo).await;
        assert_eq!((location, flag), (active, FLAG_CARGO), "cargo is not touched");
        // The loaded charge and the pending refund landed as real hangar stacks.
        let charges: i64 = f.db.query_one("SELECT COALESCE(SUM(quantity), 0)::bigint AS q FROM game.items WHERE location_id = $1 AND flag_id = $2 AND type_id = $3",
            &[&f.station, &FLAG_HANGAR, &charge_type]).await.expect("charge sum").get("q");
        assert_eq!(charges, 10, "loaded charge plus the refunded reload deposit");
        assert!(f.db.query("SELECT reload_id FROM game.pending_reloads WHERE ship_id = $1", &[&active]).await.expect("pending read").is_empty());
        let after = infinity_storage::dao::insurance::contract(&f.db, active).await.expect("insurance read").expect("still insured");
        assert_eq!((after.fraction, after.end_date), (before_insurance.fraction, before_insurance.end_date),
            "hull insurance survives the strip");
        let hull = f.db.query_one("SELECT singleton, ship_assembly_id FROM game.items WHERE item_id = $1", &[&active]).await.expect("hull row");
        assert!(hull.get::<_, bool>("singleton"), "the hull stays assembled");
        let damage = infinity_storage::dao::items::dogma::hull_override(&f.db, active, ATTR_HULL_DAMAGE).await.expect("damage read");
        assert_eq!(damage.and_then(|o| o.state).map(|s| s.value), Some(123.0), "hull damage survives the strip");

        // Repeating the strip is an idempotent no-op, never a duplicated deposit.
        rpc(&mut f.client, active, "StripFitting", &[]).await.expect("repeated strip");
        let charges: i64 = f.db.query_one("SELECT COALESCE(SUM(quantity), 0)::bigint AS q FROM game.items WHERE location_id = $1 AND flag_id = $2 AND type_id = $3",
            &[&f.station, &FLAG_HANGAR, &charge_type]).await.expect("charge sum").get("q");
        assert_eq!(charges, 10);
    }).await;
    station_cleanup(f).await;
    if let Err(panic) = result { std::panic::resume_unwind(panic) }
}

#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL pointing to a dedicated database with SDE"]
async fn strip_refuses_unstrippable_types_and_foreign_or_undocked_ships() {
    let mut f = station_setup().await;
    let ship_type = ship_type(&f.sde);
    let module_type = module_type(&f.sde);
    f.client.session.apply(vec![("stationid", Value::Int(f.station))]);

    // An unstrippable fitted type refuses the whole operation before any change.
    let unstrippable = f.sde.types.iter().find(|t| {
        t.published == Some(true) && f.sde.typelists.is_unstrippable(t.type_id, t.group_id.unwrap_or(0), t.category_id.unwrap_or(0))
    }).map(|t| t.type_id);
    if let Some(unstrippable) = unstrippable {
        let ship = insert_ship(&mut f, ship_type, true).await;
        let forbidden = insert_fitted(&f, ship, unstrippable, FLAG_HI_SLOT_FIRST, false).await;
        let module = insert_fitted(&f, ship, module_type, FLAG_HI_SLOT_FIRST + 1, false).await;
        let (notify_tx, mut notices) = tokio::sync::mpsc::unbounded_channel();
        f.client.notify_tx = notify_tx;
        let error = rpc(&mut f.client, ship, "StripFitting", &[]).await.expect_err("unstrippable type");
        let CallError::User { msg, .. } = error else { panic!("unstrippable refusal is a UserError") };
        assert_eq!(msg, infinity_core::messages::MSG_CANNOT_UNFIT_ITEM);
        assert!(notices.try_recv().is_err(), "a refused strip sends no changes");
        for (id, flag) in [(forbidden, FLAG_HI_SLOT_FIRST), (module, FLAG_HI_SLOT_FIRST + 1)] {
            let (location, flag_id, _, _, _) = item_row(&f.db, id).await;
            assert_eq!((location, flag_id), (ship, flag), "nothing moves on a refused strip");
        }
    }

    // A bound ship the caller does not own refuses.
    let outsider = fixture::create(&f.db).await.expect("outsider");
    let foreign_ship = infinity_storage::dao::items::transfers::insert(&f.db, ship_type, outsider.character, f.station, FLAG_HANGAR, 1).await.expect("foreign ship");
    f.db.execute("UPDATE game.items SET singleton = true WHERE item_id = $1", &[&foreign_ship]).await.expect("foreign hull");
    assert!(matches!(rpc(&mut f.client, foreign_ship, "StripFitting", &[]).await, Err(CallError::User { .. })));

    // An undocked session has no bound station hangar.
    f.client.session.apply(vec![("stationid", Value::None)]);
    let own = insert_ship(&mut f, ship_type, false).await;
    assert!(matches!(rpc(&mut f.client, own, "StripFitting", &[]).await, Err(CallError::User { .. })));

    fixture::cleanup(&f.db, outsider).await.expect("outsider cleanup");
    station_cleanup(f).await;
}
