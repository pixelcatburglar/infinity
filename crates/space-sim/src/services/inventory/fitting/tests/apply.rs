//! FitFitting through the real bound `invInventory` dispatch: delta apply,
//! displacement, exact shortage pairs, conservation and reapply idempotence.
//! Requires `INFINITY_TEST_DATABASE_URL` pointing to a dedicated SDE database.

use crate::services::inventory::inv_inventory::tests::{fit_args, fit_keyval, insert_fitted, insert_hangar, insert_ship, item_row, rpc, station_cleanup, station_setup, StationFixture};
use crate::services::tests::fixture;
use infinity_service::call::CallError;
use infinity_core::consts::{CATEGORY_CHARGE, CATEGORY_DRONE, CATEGORY_FIGHTER, CATEGORY_IMPLANT, CATEGORY_MODULE, CATEGORY_SHIP, CATEGORY_SUBSYSTEM, FLAG_CARGO, FLAG_DRONE_BAY, FLAG_FIGHTER_BAY, FLAG_HANGAR, FLAG_HI_SLOT_FIRST, FLAG_RIG_FIRST, FLAG_SUBSYSTEM_FIRST, GROUP_ICE_PRODUCT, GROUP_STRATEGIC_CRUISER};
use infinity_core::consts::dogma::{ATTR_CAPACITY, ATTR_DRONE_CAPACITY, ATTR_FIGHTER_CAPACITY, ATTR_HI_SLOTS, ATTR_POWER, ATTR_CPU, ATTR_REQUIRED_SKILLS, ATTR_REQUIRED_SKILL_LEVELS, ATTR_RIG_SLOTS, ATTR_UPGRADE_CAPACITY, ATTR_UPGRADE_COST, EFFECT_HI_POWER, EFFECT_LAUNCHER_FITTED, EFFECT_MED_POWER, EFFECT_ONLINE, EFFECT_RIG_SLOT, EFFECT_TURRET_FITTED};
use marshal::Value;

pub(in crate::services) struct Types {
    pub ship: i32, pub fighter_ship: i32, pub module: i32, pub charge: i32, pub drone: i32,
    pub fighter: i32, pub ice: i32, pub implant: i32, pub rig: i32,
}

fn no_skills(t: &&infinity_sde::types::TypeData) -> bool {
    ATTR_REQUIRED_SKILLS.iter().all(|&a| t.attribute(a).unwrap_or(0.0) <= 0.0)
}

/// Grant the fixture character the skills required by this type.
pub(in crate::services) async fn grant_requirements(f: &StationFixture, type_id: i32) {
    let Some(ty) = f.sde.types.get(type_id) else { return };
    for (&skill_attr, &level_attr) in ATTR_REQUIRED_SKILLS.iter().zip(ATTR_REQUIRED_SKILL_LEVELS.iter()) {
        let skill = ty.attribute(skill_attr).unwrap_or(0.0) as i32;
        let level = ty.attribute(level_attr).unwrap_or(0.0) as i32;
        if skill > 0 {
            f.db.execute("INSERT INTO game.skills (character_id, type_id, level, skill_points) VALUES ($1, $2, $3, 0) ON CONFLICT DO NOTHING",
                &[&f.owner, &skill, &level]).await.expect("grant skill");
        }
    }
}

/// Smallest published type by volume satisfying `pred`, to select stock
/// before choosing a hull with sufficient capacity.
fn smallest_by_volume(sde: &infinity_sde::Sde, pred: impl Fn(&infinity_sde::types::TypeData) -> bool) -> i32 {
    sde.types.iter()
        .filter(|t| pred(t) && t.published == Some(true) && t.volume.is_some_and(|v| v.is_finite() && v > 0.0))
        .min_by(|a, b| a.volume.unwrap_or(f64::MAX).total_cmp(&b.volume.unwrap_or(f64::MAX)))
        .expect("published type with finite volume").type_id
}

/// Client dogma `attrRigSize` (`services/effects/fitting.rs` `RIG_SIZE`).
const RIG_SIZE: i32 = 1547;

/// Compatible selection: demanded items are picked first, then hulls whose
/// real holds fit the stocked quantities.
pub(in crate::services) fn types(sde: &infinity_sde::Sde) -> Types {
    let charge = smallest_by_volume(sde, |t| t.category_id == Some(CATEGORY_CHARGE));
    let drone = smallest_by_volume(sde, |t| t.category_id == Some(CATEGORY_DRONE));
    let fighter = smallest_by_volume(sde, |t| t.category_id == Some(CATEGORY_FIGHTER));
    let ice = smallest_by_volume(sde, |t| t.group_id == Some(GROUP_ICE_PRODUCT));
    let implant = smallest_by_volume(sde, |t| t.category_id == Some(CATEGORY_IMPLANT));
    // A hi module carrying no turret/launcher hardpoint or skill demand.
    let module = sde.types.iter().find(|t| t.published == Some(true) && t.category_id == Some(CATEGORY_MODULE)
        && sde.types.effects(t.type_id).iter().any(|e| e.effect_id == EFFECT_HI_POWER)
        && has_online(sde, t.type_id)
        && !sde.types.effects(t.type_id).iter().any(|e| e.effect_id == EFFECT_TURRET_FITTED || e.effect_id == EFFECT_LAUNCHER_FITTED)
        && no_skills(&t) && t.volume.is_some_and(|v| v.is_finite() && v > 0.0))
        .expect("published hi module without hardpoint or skill needs").type_id;
    // The rig with the lowest upgrade cost so the most hulls take it.
    let rig = sde.types.iter().filter(|t| t.published == Some(true) && t.category_id == Some(CATEGORY_MODULE)
        && sde.types.effects(t.type_id).iter().any(|e| e.effect_id == EFFECT_RIG_SLOT))
        .min_by(|a, b| a.attribute(ATTR_UPGRADE_COST).unwrap_or(0.0).total_cmp(&b.attribute(ATTR_UPGRADE_COST).unwrap_or(0.0)))
        .expect("published rig").type_id;
    let volume_of = |id: i32| sde.types.get(id).and_then(|t| t.volume).unwrap_or(0.0);
    let rig_cost = sde.types.get(rig).and_then(|t| t.attribute(ATTR_UPGRADE_COST)).unwrap_or(0.0);
    let rig_size = sde.types.get(rig).and_then(|t| t.attribute(RIG_SIZE)).unwrap_or(0.0);
    let cargo_needed = 40.0 * volume_of(charge) + 7.0 * volume_of(ice) + volume_of(implant);
    let ship = sde.types.iter().find(|t| t.published == Some(true) && t.category_id == Some(CATEGORY_SHIP)
        && t.fit_attribute(ATTR_HI_SLOTS).is_some_and(|v| v >= 2.0)
        && t.fit_attribute(ATTR_RIG_SLOTS).is_some_and(|v| v >= 1.0)
        && t.fit_attribute(ATTR_CAPACITY).is_some_and(|v| v.is_finite() && v >= cargo_needed)
        && t.fit_attribute(ATTR_DRONE_CAPACITY).is_some_and(|v| v.is_finite() && v >= 3.0 * volume_of(drone))
        && t.fit_attribute(ATTR_UPGRADE_CAPACITY).is_some_and(|v| v.is_finite() && v >= rig_cost)
        && t.fit_attribute(RIG_SIZE).is_none_or(|v| v == 0.0 || v == rig_size))
        .expect("published ship matching this case's slots, holds and calibration").type_id;
    let fighter_ship = sde.types.iter().find(|t| t.published == Some(true) && t.category_id == Some(CATEGORY_SHIP)
        && t.fit_attribute(ATTR_FIGHTER_CAPACITY).is_some_and(|v| v.is_finite() && v >= 2.0 * volume_of(fighter)))
        .expect("published fighter-capable ship fitting the chosen fighters").type_id;
    Types { ship, fighter_ship, module, charge, drone, fighter, ice, implant, rig }
}

fn has_online(sde: &infinity_sde::Sde, type_id: i32) -> bool {
    sde.types.effects(type_id).iter().any(|e| i64::from(e.effect_id) == EFFECT_ONLINE)
}

fn missing_list(value: &Value) -> Vec<(i64, i64)> {
    value.items().expect("missing list").iter().map(|entry| {
        let pair = entry.items().expect("missing tuple");
        (pair[0].as_int().unwrap(), pair[1].as_int().unwrap())
    }).collect()
}

fn empty() -> Value { Value::Dict(vec![]) }

#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL pointing to a dedicated database with SDE"]
async fn fit_fills_slots_and_bays_reports_shortage_and_reapplies_idempotently() {
    let mut f = station_setup().await;
    let result = crate::tests::catch_scenario(async {
        let t = types(&f.sde);
        let ship = insert_ship(&mut f, t.ship, true).await;
        f.client.session.apply(vec![("stationid", Value::Int(f.station))]);
        grant_requirements(&f, t.rig).await;
        let first = insert_hangar(&f, t.module, 1, false).await;
        let second = insert_hangar(&f, t.module, 1, true).await;
        let rig = insert_hangar(&f, t.rig, 1, true).await;
        // Packaged stock has no instance overrides; give the hull fitting room.
        for attribute in [infinity_core::consts::dogma::ATTR_CPU_OUTPUT, infinity_core::consts::dogma::ATTR_POWER_OUTPUT] {
            assert!(infinity_storage::dao::items::dogma::set_override(&f.db, ship, attribute, 1_000_000.0).await.expect("hull fitting output"));
        }
        for id in [second, rig] {
            for attribute in [ATTR_CPU, ATTR_POWER] {
                assert!(infinity_storage::dao::items::dogma::set_override(&f.db, id, attribute, 0.0).await.expect("requirement override"));
            }
        }
        let ammo = insert_hangar(&f, t.charge, 50, false).await;
        let drones = insert_hangar(&f, t.drone, 3, false).await;
        let ice = insert_hangar(&f, t.ice, 7, false).await;
        let implant = insert_hangar(&f, t.implant, 1, false).await;
        let items = Value::Dict(vec![
            (Value::Int(i64::from(t.module)), Value::List(vec![Value::Int(first), Value::Int(second)])),
            (Value::Int(i64::from(t.rig)), Value::List(vec![Value::Int(rig)])),
            (Value::Int(i64::from(t.charge)), Value::List(vec![Value::Int(ammo)])),
            (Value::Int(i64::from(t.drone)), Value::List(vec![Value::Int(drones)])),
            (Value::Int(i64::from(t.ice)), Value::List(vec![Value::Int(ice)])),
            (Value::Int(i64::from(t.implant)), Value::List(vec![Value::Int(implant)])),
        ]);
        let kv = fit_keyval(
            Value::Dict(vec![
                (Value::Int(i64::from(FLAG_HI_SLOT_FIRST)), Value::Int(i64::from(t.module))),
                (Value::Int(i64::from(FLAG_HI_SLOT_FIRST + 1)), Value::Int(i64::from(t.module))),
                (Value::Int(i64::from(FLAG_RIG_FIRST)), Value::Int(i64::from(t.rig))),
            ]),
            Value::Dict(vec![(Value::Int(i64::from(t.charge)), Value::Int(30))]),
            Value::Dict(vec![(Value::Int(i64::from(t.drone)), Value::Int(5))]),
            empty(),
            Value::Dict(vec![(Value::Int(i64::from(t.ice)), Value::Int(7))]),
            Value::Dict(vec![(Value::Int(i64::from(t.implant)), Value::Int(1))]),
        );
        // Explicit cargo merges with charges into the same cargo target: 40 total.
        let cargo = Value::Dict(vec![(Value::Int(i64::from(t.charge)), Value::Int(10))]);
        let args = fit_args(ship, t.ship, items, f.station, kv, cargo, true);
        let result = rpc(&mut f.client, ship, "FitFitting", &args).await.expect("apply");
        assert_eq!(missing_list(&result), vec![(i64::from(t.drone), 2)], "only the missing drones are reported");
        for (id, flag) in [(first, FLAG_HI_SLOT_FIRST), (second, FLAG_HI_SLOT_FIRST + 1)] {
            let (location, flag_id, quantity, singleton, online) = item_row(&f.db, id).await;
            assert_eq!((location, flag_id, quantity, singleton, online), (ship, flag, 1, true, has_online(&f.sde, t.module)),
                "module {id} must land fitted at its slot");
        }
        let (location, flag_id, _, singleton, _) = item_row(&f.db, rig).await;
        assert_eq!((location, flag_id, singleton), (ship, FLAG_RIG_FIRST, true), "the rig lands in the empty rig slot");
        let fitted_events = crate::db::outbox::tests::events(&f.db, "ModuleFitted", f.owner).await;
        assert_eq!(fitted_events.len(), 3, "only the two modules and rig are fitted");
        for (id, flag) in [(first, FLAG_HI_SLOT_FIRST), (second, FLAG_HI_SLOT_FIRST + 1), (rig, FLAG_RIG_FIRST)] {
            assert!(fitted_events.iter().any(|event| matches!(event,
                crate::lua::events::GameEvent::ModuleFitted { char_id, ship_id, item_id, slot_flag, .. }
                    if *char_id == f.owner && *ship_id == ship && *item_id == id && *slot_flag == flag)));
        }
        // Charges, ice and implants went to cargo as plain stacks; nothing was
        // autoloaded and nothing was implanted.
        let cargo_of = |type_id: i32| {
            let db = f.db.clone(); let ship_id = ship;
            async move {
                db.query_one("SELECT COALESCE(SUM(quantity), 0)::bigint AS q FROM game.items WHERE location_id = $1 AND flag_id = $2 AND type_id = $3",
                    &[&ship_id, &FLAG_CARGO, &type_id]).await.expect("cargo sum").get::<_, i64>("q")
            }
        };
        assert_eq!(cargo_of(t.charge).await, 40);
        assert_eq!(cargo_of(t.ice).await, 7);
        assert_eq!(cargo_of(t.implant).await, 1);
        let loaded = f.db.query("SELECT flag_id FROM game.module_charges WHERE ship_id = $1", &[&ship]).await.expect("no autoload");
        assert!(loaded.is_empty(), "FitFitting must not autoload charges");
        let bay = item_row(&f.db, drones).await;
        assert_eq!((bay.0, bay.1, bay.2), (ship, FLAG_DRONE_BAY, 3));

        // Reapplying the satisfied fit consumes nothing more: existing cargo and
        // bay quantities are targets, not amounts to re-add.
        let again = rpc(&mut f.client, ship, "FitFitting", &args).await.expect("reapply");
        assert_eq!(missing_list(&again), vec![(i64::from(t.drone), 2)]);
        assert_eq!(crate::db::outbox::tests::events(&f.db, "ModuleFitted", f.owner).await, fitted_events,
            "reapplying retained occupants emits no additional fitting facts");
        assert_eq!(cargo_of(t.charge).await, 40, "reapply must not double-deposit cargo");
        let bay = item_row(&f.db, drones).await;
        assert_eq!(bay.2, 3);

        // No hull in the SDE has both drone and fighter bays. A second bound
        // ship carries the fighter demand; insert_ship synchronizes the
        // active-ship row and session.
        let fighter_ship = insert_ship(&mut f, t.fighter_ship, true).await;
        let fighters = insert_hangar(&f, t.fighter, 2, false).await;
        let items = Value::Dict(vec![(Value::Int(i64::from(t.fighter)), Value::List(vec![Value::Int(fighters)]))]);
        let kv = fit_keyval(empty(), empty(), empty(), Value::Dict(vec![(Value::Int(i64::from(t.fighter)), Value::Int(2))]), empty(), empty());
        let args = fit_args(fighter_ship, t.fighter_ship, items, f.station, kv, empty(), true);
        let result = rpc(&mut f.client, fighter_ship, "FitFitting", &args).await.expect("fighter apply");
        assert!(missing_list(&result).is_empty(), "the fighter leg applies fully on a fighter-capable hull");
        let bay = item_row(&f.db, fighters).await;
        assert_eq!((bay.0, bay.1, bay.2), (fighter_ship, FLAG_FIGHTER_BAY, 2));
        let again = rpc(&mut f.client, fighter_ship, "FitFitting", &args).await.expect("fighter reapply");
        assert!(missing_list(&again).is_empty());
        let bay = item_row(&f.db, fighters).await;
        assert_eq!((bay.0, bay.1, bay.2), (fighter_ship, FLAG_FIGHTER_BAY, 2), "reapply must not duplicate fighters");
    }).await;
    station_cleanup(f).await;
    if let Err(panic) = result { std::panic::resume_unwind(panic) }
}

#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL pointing to a dedicated database with SDE"]
async fn fit_displaces_mismatched_occupant_but_shortage_keeps_the_working_one() {
    let mut f = station_setup().await;
    let t = types(&f.sde);
    let other_module = f.sde.types.iter().find(|ty| ty.published == Some(true) && ty.category_id == Some(CATEGORY_MODULE)
        && ty.type_id != t.module && f.sde.types.effects(ty.type_id).iter().any(|e| e.effect_id == EFFECT_HI_POWER) && no_skills(&ty))
        .expect("a second hi module type").type_id;
    let third_module = f.sde.types.iter().find(|ty| ty.published == Some(true) && ty.category_id == Some(CATEGORY_MODULE)
        && ty.type_id != t.module && ty.type_id != other_module && f.sde.types.effects(ty.type_id).iter().any(|e| e.effect_id == EFFECT_HI_POWER) && no_skills(&ty))
        .expect("a third hi module type").type_id;
    let ship = insert_ship(&mut f, t.ship, true).await;
    f.client.session.apply(vec![("stationid", Value::Int(f.station))]);
    let occupant = insert_fitted(&f, ship, other_module, FLAG_HI_SLOT_FIRST, false).await;
    let keeper = insert_fitted(&f, ship, third_module, FLAG_HI_SLOT_FIRST + 1, false).await;
    let candidate = insert_hangar(&f, t.module, 1, true).await;
    let items = Value::Dict(vec![(Value::Int(i64::from(t.module)), Value::List(vec![Value::Int(candidate)]))]);
    let kv = fit_keyval(
        Value::Dict(vec![
            (Value::Int(i64::from(FLAG_HI_SLOT_FIRST)), Value::Int(i64::from(t.module))),
            // Slot 2 demands a type with no stock anywhere: the demand is
            // reported missing and the working occupant stays in place.
            (Value::Int(i64::from(FLAG_HI_SLOT_FIRST + 1)), Value::Int(i64::from(t.module))),
        ]),
        empty(), empty(), empty(), empty(), empty(),
    );
    let args = fit_args(ship, t.ship, items, f.station, kv, empty(), true);
    let result = rpc(&mut f.client, ship, "FitFitting", &args).await.expect("apply");
    assert_eq!(missing_list(&result), vec![(i64::from(t.module), 1)], "only the unsupplied slot is missing");
    let (_, flag_id, _, _, _) = item_row(&f.db, candidate).await;
    assert_eq!(flag_id, FLAG_HI_SLOT_FIRST);
    let (location, flag_id, _, _, _) = item_row(&f.db, occupant).await;
    assert_eq!((location, flag_id), (f.station, FLAG_HANGAR), "the displaced occupant returns to the hangar");
    let (location, flag_id, _, _, _) = item_row(&f.db, keeper).await;
    assert_eq!((location, flag_id), (ship, FLAG_HI_SLOT_FIRST + 1), "a shortage never unloads the working module");
    station_cleanup(f).await;
}

#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL pointing to a dedicated database with SDE"]
async fn fit_refuses_illegal_slots_foreign_candidates_and_stale_binding_without_changes() {
    let mut f = station_setup().await;
    let outsider = fixture::create(&f.db).await.expect("outsider");
    let t = types(&f.sde);
    let med_module = f.sde.types.iter().find(|ty| ty.published == Some(true) && ty.category_id == Some(CATEGORY_MODULE)
        && f.sde.types.effects(ty.type_id).iter().any(|e| e.effect_id == EFFECT_MED_POWER) && no_skills(&ty))
        .expect("a med module type").type_id;
    let ship = insert_ship(&mut f, t.ship, true).await;
    f.client.session.apply(vec![("stationid", Value::Int(f.station))]);

    // A slot demand for a type that cannot sit at that flag is a structural
    // refusal that rolls the whole call back, never reported as missing.
    let legal = insert_hangar(&f, t.module, 1, true).await;
    let wrong = insert_hangar(&f, med_module, 1, true).await;
    let items = Value::Dict(vec![
        (Value::Int(i64::from(t.module)), Value::List(vec![Value::Int(legal)])),
        (Value::Int(i64::from(med_module)), Value::List(vec![Value::Int(wrong)])),
    ]);
    let kv = fit_keyval(
        Value::Dict(vec![
            (Value::Int(i64::from(FLAG_HI_SLOT_FIRST)), Value::Int(i64::from(t.module))),
            (Value::Int(i64::from(FLAG_HI_SLOT_FIRST + 1)), Value::Int(i64::from(med_module))),
        ]),
        empty(), empty(), empty(), empty(), empty(),
    );
    let args = fit_args(ship, t.ship, items, f.station, kv, empty(), true);
    assert!(matches!(rpc(&mut f.client, ship, "FitFitting", &args).await, Err(CallError::User { .. })),
        "an illegal slot demand must refuse");
    for id in [legal, wrong] {
        let (location, flag_id, _, _, _) = item_row(&f.db, id).await;
        assert_eq!((location, flag_id), (f.station, FLAG_HANGAR), "a refused call moves nothing");
    }
    assert!(f.db.query("SELECT item_id FROM game.items WHERE location_id = $1", &[&ship]).await.expect("children").is_empty(),
        "a refused call leaves the ship empty");

    // A foreign candidate is refused, not skipped.
    let foreign = infinity_storage::dao::items::transfers::insert(&f.db, t.module, outsider.character, f.station, FLAG_HANGAR, 1).await.expect("foreign item");
    f.db.execute("UPDATE game.items SET singleton = true WHERE item_id = $1", &[&foreign]).await.expect("foreign singleton");
    let items = Value::Dict(vec![(Value::Int(i64::from(t.module)), Value::List(vec![Value::Int(foreign)]))]);
    let kv = fit_keyval(Value::Dict(vec![(Value::Int(i64::from(FLAG_HI_SLOT_FIRST)), Value::Int(i64::from(t.module)))]), empty(), empty(), empty(), empty(), empty());
    let args = fit_args(ship, t.ship, items.clone(), f.station, kv.clone(), empty(), true);
    assert!(matches!(rpc(&mut f.client, ship, "FitFitting", &args).await, Err(CallError::User { .. })),
        "a foreign candidate must refuse");
    let (location, _, _, _, _) = item_row(&f.db, foreign).await;
    assert_eq!(location, f.station, "the foreign item must not move");

    // Binding a different item than the ship argument refuses outright.
    let other = insert_hangar(&f, t.module, 1, true).await;
    let args = fit_args(ship, t.ship, items.clone(), f.station, kv.clone(), empty(), true);
    assert!(matches!(rpc(&mut f.client, other, "FitFitting", &args).await, Err(CallError::User { .. })),
        "a bound object other than the ship argument must refuse");

    // A wrong ship type refuses before any change.
    let args = fit_args(ship, t.ship + 1, items, f.station, kv, empty(), true);
    assert!(matches!(rpc(&mut f.client, ship, "FitFitting", &args).await, Err(CallError::User { .. })),
        "a mismatched ship type must refuse");
    fixture::cleanup(&f.db, outsider).await.expect("outsider cleanup");
    station_cleanup(f).await;
}

#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL pointing to a dedicated database with SDE"]
async fn fit_replaces_subsystem_combination_as_one_legal_set() {
    let mut f = station_setup().await;
    use infinity_core::consts::dogma::subsystems::{FITS_TO_SHIP_TYPE, SUBSYSTEM_SLOT};
    // A strategic cruiser plus, for each of its four visible subsystem slots,
    // two distinct legal member types: an old combination and a demanded one.
    let t3c = f.sde.types.iter().find(|t| t.published == Some(true) && t.group_id == Some(GROUP_STRATEGIC_CRUISER as i32))
        .expect("test SDE must contain a strategic cruiser").type_id;
    let mut old_types: Vec<i32> = Vec::new();
    let mut new_types: Vec<i32> = Vec::new();
    for index in 0..infinity_core::consts::VISIBLE_SUBSYSTEMS {
        let flag = FLAG_SUBSYSTEM_FIRST + index;
        let mut options = f.sde.types.iter().filter(|t| t.category_id == Some(CATEGORY_SUBSYSTEM)
            && t.attribute(FITS_TO_SHIP_TYPE) == Some(t3c as f64)
            && t.attribute(SUBSYSTEM_SLOT) == Some(flag as f64)).map(|t| t.type_id);
        let old = options.next().unwrap_or_else(|| panic!("test SDE must contain an old subsystem type for flag {flag}"));
        let new = options.next().unwrap_or_else(|| panic!("test SDE must contain a second subsystem type for flag {flag}"));
        old_types.push(old);
        new_types.push(new);
    }
    for &sub in old_types.iter().chain(&new_types) { grant_requirements(&f, sub).await; }
    let ship = insert_ship(&mut f, t3c, true).await;
    f.client.session.apply(vec![("stationid", Value::Int(f.station))]);
    // The installed combination: one old member per visible slot.
    let mut incumbents = Vec::new();
    for (index, &sub) in old_types.iter().enumerate() {
        incumbents.push(insert_fitted(&f, ship, sub, FLAG_SUBSYSTEM_FIRST + index as i32, false).await);
    }
    let mut items_entries = Vec::new();
    let mut candidates = Vec::new();
    for &sub in &new_types {
        let item = insert_hangar(&f, sub, 1, true).await;
        candidates.push(item);
        items_entries.push((Value::Int(i64::from(sub)), Value::List(vec![Value::Int(item)])));

    }
    let kv = fit_keyval(
        Value::Dict(new_types.iter().enumerate().map(|(i, &sub)| (Value::Int(i64::from(FLAG_SUBSYSTEM_FIRST + i as i32)), Value::Int(i64::from(sub)))).collect()),
        empty(), empty(), empty(), empty(), empty(),
    );
    let items = Value::Dict(items_entries);
    let args = fit_args(ship, t3c, items, f.station, kv, empty(), true);
    let result = rpc(&mut f.client, ship, "FitFitting", &args).await.expect("subsystem apply");
    assert!(missing_list(&result).is_empty(), "a complete legal combination replaces fully");
    for (index, &item) in candidates.iter().enumerate() {
        let (location, flag_id, _, _, _) = item_row(&f.db, item).await;
        assert_eq!((location, flag_id), (ship, FLAG_SUBSYSTEM_FIRST + index as i32), "every demanded member lands");
    }
    for &incumbent in &incumbents {
        let (location, flag_id, _, _, _) = item_row(&f.db, incumbent).await;
        assert_eq!((location, flag_id), (f.station, FLAG_HANGAR), "every replaced member returns to the hangar");
    }
    station_cleanup(f).await;
}

#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL pointing to a dedicated database with SDE"]
async fn fit_online_refusal_preserves_resources_for_the_next_candidate() {
    use infinity_core::consts::dogma::{ATTR_CPU_LOAD, ATTR_CPU_OUTPUT, ATTR_POWER_LOAD, ATTR_POWER_OUTPUT};
    let mut f = station_setup().await;
    let result = crate::tests::catch_scenario(async {
        let t = types(&f.sde);
        assert!(has_online(&f.sde, t.module), "fixture must exercise onlining");
        let ship = insert_ship(&mut f, t.ship, true).await;
        f.client.session.apply(vec![("stationid", Value::Int(f.station))]);
        for (attribute, value) in [(ATTR_HI_SLOTS, 3.0), (ATTR_CPU_OUTPUT, 10.0), (ATTR_POWER_OUTPUT, 10.0)] {
            assert!(infinity_storage::dao::items::dogma::set_override(&f.db, ship, attribute, value).await.unwrap());
        }
        let mut ids = Vec::new();
        for cpu in [6.0, 6.0, 3.0] {
            let id = insert_hangar(&f, t.module, 1, true).await;
            for (attribute, value) in [(ATTR_CPU, cpu), (ATTR_POWER, 0.0)] {
                assert!(infinity_storage::dao::items::dogma::set_override(&f.db, id, attribute, value).await.unwrap());
            }
            ids.push(id);
        }
        let items = Value::Dict(vec![(Value::Int(i64::from(t.module)), Value::List(ids.iter().copied().map(Value::Int).collect()))]);
        let slots = Value::Dict((0..3).map(|offset| (Value::Int(i64::from(FLAG_HI_SLOT_FIRST + offset)), Value::Int(i64::from(t.module)))).collect());
        let kv = fit_keyval(slots, empty(), empty(), empty(), empty(), empty());
        let args = fit_args(ship, t.ship, items, f.station, kv, empty(), false);
        let reply = rpc(&mut f.client, ship, "FitFitting", &args).await.expect("resource-limited fit succeeds");
        assert!(missing_list(&reply).is_empty());
        for (offset, (&id, online)) in ids.iter().zip([true, false, true]).enumerate() {
            let row = item_row(&f.db, id).await;
            assert_eq!((row.0, row.1, row.4), (ship, FLAG_HI_SLOT_FIRST + offset as i32, online));
        }
        let fit = crate::services::fit::Fit::load(&f.db, f.sde.clone(), f.owner, ship).await.unwrap();
        assert!((fit.dogma.value(infinity_dogma::Key::Ship, ATTR_CPU_LOAD) - 9.0).abs() < 1e-6);
        assert!(fit.dogma.value(infinity_dogma::Key::Ship, ATTR_POWER_LOAD) <= fit.dogma.value(infinity_dogma::Key::Ship, ATTR_POWER_OUTPUT));
    }).await;
    station_cleanup(f).await;
    if let Err(panic) = result { std::panic::resume_unwind(panic) }
}
