//! Three isolated real player flows, using the existing station fitting fixture.
//! Payload selection is shared with FitFitting tests, not a second SDE model.
use super::capture::{Capture, Step};
use crate::services::inventory::inv_inventory::tests::{StationFixture, station_setup, station_cleanup, insert_ship, insert_hangar, fit_keyval, item_row};
use crate::services::inventory::fitting::tests::apply::{types, grant_requirements};
use crate::services::tests::fixture;
use infinity_core::consts::{*, dogma::*};
use marshal::Value;
use serde_json::{json, Value as Json};

fn map(pairs: &[(i32, i64)]) -> Value {
    Value::Dict(pairs.iter().map(|&(k,v)| (Value::Int(i64::from(k)), Value::Int(v))).collect())
}
fn step(id: &'static str, f: &StationFixture, ship: i32, payload: [&[(i32,i64)];6], cargo: &[(i32,i64)], rigs: bool, count: i64, container: Option<i64>, low: bool, expected: Json) -> Step {
    let fields = ["modulesByFlag", "chargesByType", "dronesByType", "fightersByTypeID", "iceByType", "implantsByTypeID"];
    let info: serde_json::Map<String, Json> = fields.iter().zip(payload).map(|(k,v)| ((*k).into(), json!(v))).collect();
    let json_kwargs = json!({"shipTypeID":ship,"fitInfo":info,"itemLocationID":f.station,"cargoItemsByType":cargo,
        "fitRigs":rigs,"name":id,"numToFit":count,"itemContainerID":container,"preferLowServiceLife":low});
    let kwargs = Value::Dict(vec![
        (Value::str("shipTypeID"), Value::Int(i64::from(ship))),
        (Value::str("fitInfo"), fit_keyval(map(payload[0]),map(payload[1]),map(payload[2]),map(payload[3]),map(payload[4]),map(payload[5]))),
        (Value::str("itemLocationID"), Value::Int(f.station)), (Value::str("cargoItemsByType"), map(cargo)),
        (Value::str("fitRigs"), Value::Bool(rigs)), (Value::str("name"), Value::unicode(id)),
        (Value::str("numToFit"), Value::Int(count)), (Value::str("itemContainerID"), container.map(Value::Int).unwrap_or(Value::None)),
        (Value::str("preferLowServiceLife"), Value::Bool(low)),
    ]);
    Step { id, kwargs, json_kwargs, expected, error: Json::Null }
}
async fn dock(f: &mut StationFixture) {
    // appConst.stationServiceFitting, the same service gate as the client.
    const FITTING_SERVICE: i32 = 17;
    let station = f.sde.map.stations().find(|s| f.sde.industry.has_service(s.operation_id, FITTING_SERVICE)).expect("NPC fitting station").station_id;
    f.station = station;
    f.db.execute("UPDATE game.characters SET station_id=$2 WHERE character_id=$1", &[&f.owner,&station]).await.unwrap();
    f.client.session.apply(vec![("stationid",Value::Int(station))]);
}
async fn active(f: &StationFixture, id: i64) {
    assert_eq!(f.client.session.int("shipid"), Some(id));
    assert_eq!(f.db.query_one("SELECT ship_id FROM game.characters WHERE character_id=$1", &[&f.owner]).await.unwrap().get::<_,Option<i64>>("ship_id"), Some(id));
}
async fn hulls(f: &StationFixture, kind: i32) -> Vec<i64> {
    f.db.query("SELECT item_id FROM game.items WHERE owner_id=$1 AND type_id=$2 AND singleton AND name IS NOT NULL ORDER BY item_id", &[&f.owner,&kind]).await.unwrap().iter().map(|r|r.get("item_id")).collect()
}
async fn contents(f: &StationFixture, ship: i64, kind: i32, flag: i32, quantity: i64) {
    let actual: i64 = f.db.query_one("SELECT COALESCE(sum(quantity),0)::bigint AS quantity FROM game.items WHERE owner_id=$1 AND location_id=$2 AND type_id=$3 AND flag_id=$4", &[&f.owner,&ship,&kind,&flag]).await.unwrap().get("quantity");
    assert_eq!(actual,quantity,"ship {ship} type {kind} flag {flag}");
}
async fn cleanup(f: StationFixture) {
    let rows = fixture::capture_fixture_rows(&f.db,&[f.fixture],&[]).await.unwrap();
    let db = f.db.clone(); station_cleanup(f).await;
    fixture::assert_fixture_removed(&db,&rows).await.unwrap();
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run this exact test in its own process"]
async fn full_fits_preserve_active_ship_and_payload_destinations() {
    let mut f = station_setup().await;
    let result = crate::tests::catch_scenario(async {
        dock(&mut f).await;
        let t = types(&f.sde);
        let original = insert_ship(&mut f, TYPE_CAPSULE, true).await;
        grant_requirements(&f,t.rig).await;
        // Two complete fits and two cargo-rig fits use the same real hull type.
        insert_hangar(&f,t.ship,4,false).await;
        for (kind,qty) in [(t.module,4),(t.rig,4),(t.charge,8),(t.drone,4),(t.ice,4),(t.implant,4)] {
            insert_hangar(&f,kind,qty,false).await;
        }
        insert_hangar(&f,t.fighter_ship,2,false).await;
        insert_hangar(&f,t.fighter,2,false).await;
        let modular = f.sde.types.iter().find(|t| t.published==Some(true) && t.group_id.map(i64::from)==Some(GROUP_STRATEGIC_CRUISER)).unwrap().type_id;
        insert_hangar(&f,modular,2,false).await;
        let mut subsystems = Vec::new();
        for flag in FLAG_SUBSYSTEM_FIRST..=FLAG_SUBSYSTEM_SLOT3 {
            let kind = f.sde.types.iter().find(|t| t.published==Some(true) && t.category_id==Some(CATEGORY_SUBSYSTEM)
                && t.attribute(subsystems::SUBSYSTEM_SLOT)==Some(f64::from(flag))
                && t.attribute(subsystems::FITS_TO_SHIP_TYPE)==Some(f64::from(modular))).unwrap().type_id;
            insert_hangar(&f,kind,2,false).await; grant_requirements(&f,kind).await;
            subsystems.push((flag,i64::from(kind)));
        }
        let modules = [(FLAG_HI_SLOT_FIRST,i64::from(t.module)),(FLAG_RIG_FIRST,i64::from(t.rig))];
        let ammo=[(t.charge,2)]; let drones=[(t.drone,1)]; let ice=[(t.ice,1)]; let implants=[(t.implant,1)];
        let payload=[modules.as_slice(),ammo.as_slice(),drones.as_slice(),&[],ice.as_slice(),implants.as_slice()];
        let steps = vec![
            step("fitted_rigs",&f,t.ship,payload,&[],true,2,None,false,json!({"kind":"none"})),
            step("cargo_rigs",&f,t.ship,payload,&[(t.rig,1)],false,2,None,false,json!({"kind":"none"})),
            step("fighter_bays",&f,t.fighter_ship,[&[],&[],&[],&[(t.fighter,1)],&[],&[]],&[],true,2,None,false,json!({"kind":"none"})),
            step("subsystem_sets",&f,modular,[&subsystems,&[],&[],&[],&[],&[]],&[],true,2,None,false,json!({"kind":"none"})),
        ];
        let mut capture=Capture::freeze("full_fits_preserve_active_ship_and_payload_destinations",&steps);
        for s in &steps { capture.call(&mut f.client,s).await; active(&f,original).await; }
        let ships=hulls(&f,t.ship).await; assert_eq!(ships.len(),4);
        for ship in ships {
            contents(&f,ship,t.module,FLAG_HI_SLOT_FIRST,1).await;
            for (kind,flag,qty) in [(t.charge,FLAG_CARGO,2),(t.drone,FLAG_DRONE_BAY,1),(t.ice,FLAG_CARGO,1),(t.implant,FLAG_CARGO,1)] { contents(&f,ship,kind,flag,qty).await; }
            let name: String=f.db.query_one("SELECT name FROM game.items WHERE item_id=$1",&[&ship]).await.unwrap().get("name");
            contents(&f,ship,t.rig,if name=="fitted_rigs" {FLAG_RIG_FIRST} else {FLAG_CARGO},1).await;
            contents(&f,ship,t.rig,if name=="fitted_rigs" {FLAG_CARGO} else {FLAG_RIG_FIRST},0).await;
        }
        let fighter_hulls=hulls(&f,t.fighter_ship).await; assert_eq!(fighter_hulls.len(),2);
        for ship in fighter_hulls { contents(&f,ship,t.fighter,FLAG_FIGHTER_BAY,1).await; }
        let modular_hulls=hulls(&f,modular).await; assert_eq!(modular_hulls.len(),2);
        for ship in modular_hulls { for &(flag,kind) in &subsystems { contents(&f,ship,kind as i32,flag,1).await; } }
        assert!(f.db.query("SELECT 1 FROM game.items WHERE owner_id=$1 AND location_id=$1 AND flag_id=$2",&[&f.owner,&FLAG_IMPLANT]).await.unwrap().is_empty(),"implants stay cargo, never injected");
        capture.finish();
    }).await;
    cleanup(f).await; if let Err(panic)=result { std::panic::resume_unwind(panic); }
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run this exact test in its own process"]
async fn later_shortage_and_partial_preserve_committed_ship() {
    let mut f=station_setup().await;
    let result=crate::tests::catch_scenario(async {
        dock(&mut f).await; let t=types(&f.sde);
        let original=insert_ship(&mut f,TYPE_CAPSULE,true).await;
        let hull=insert_hangar(&f,t.ship,2,false).await;
        insert_hangar(&f,t.module,1,false).await;
        // The partial case uses another hull type, so selection cannot consume
        // its known qty-one ID in the preceding shortage call.
        let partial_type=f.sde.types.iter().find(|ty|ty.published==Some(true) && ty.category_id==Some(CATEGORY_SHIP)
            && ty.type_id!=t.ship && ty.type_id!=TYPE_CAPSULE && ty.group_id.map(i64::from)!=Some(GROUP_STRATEGIC_CRUISER)
            && ty.fit_attribute(ATTR_HI_SLOTS).is_some_and(|n|n>=1.0)).unwrap().type_id;
        let partial=insert_hangar(&f,partial_type,1,false).await;
        let module=f.sde.types.iter().find(|ty|ty.published==Some(true) && ty.category_id==Some(CATEGORY_MODULE)
            && f.sde.types.effects(ty.type_id).iter().any(|e|e.effect_id==EFFECT_HI_POWER)
            && ATTR_REQUIRED_SKILLS.iter().any(|&a|ty.attribute(a).is_some_and(|s|s>0.0))).unwrap().type_id;
        let stock=insert_hangar(&f,module,1,false).await;
        let steps=vec![
            step("second_shortage",&f,t.ship,[&[(FLAG_HI_SLOT_FIRST,i64::from(t.module))],&[],&[],&[],&[],&[]],&[],true,2,None,false,json!({"kind":"shortage","missing":[[t.module,1]],"failedShipID":null})),
            step("skill_partial",&f,partial_type,[&[(FLAG_HI_SLOT_FIRST,i64::from(module))],&[],&[],&[],&[],&[]],&[],true,1,None,false,json!({"kind":"shortage","missing":[[module,1]],"failedShipID":partial})),
        ];
        let mut capture=Capture::freeze("later_shortage_and_partial_preserve_committed_ship",&steps);
        capture.call(&mut f.client,&steps[0]).await;
        let ships=hulls(&f,t.ship).await; assert_eq!(ships.len(),1);
        contents(&f,ships[0],t.module,FLAG_HI_SLOT_FIRST,1).await;
        assert_eq!(item_row(&f.db,hull).await.2,1); assert!(!item_row(&f.db,hull).await.3);
        capture.call(&mut f.client,&steps[1]).await;
        assert!(item_row(&f.db,partial).await.3);
        contents(&f,partial,module,FLAG_HI_SLOT_FIRST,0).await;
        assert_eq!(item_row(&f.db,stock).await.0,f.station);
        contents(&f,ships[0],t.module,FLAG_HI_SLOT_FIRST,1).await;
        active(&f,original).await; capture.finish();
    }).await;
    cleanup(f).await; if let Err(panic)=result { std::panic::resume_unwind(panic); }
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run this exact test in its own process"]
async fn lifetime_selection_and_container_take_authority() {
    use infinity_storage::dao::{items::service_life, repairable_ship::ItemId};
    let mut f=station_setup().await;
    let outsider=fixture::create(&f.db).await.unwrap();
    let mut corporation=None;
    let result=crate::tests::catch_scenario(async {
        dock(&mut f).await; let t=types(&f.sde);
        let original=insert_ship(&mut f,TYPE_CAPSULE,true).await;
        let packaged=insert_hangar(&f,t.ship,4,false).await;
        let pristine=insert_hangar(&f,t.module,1,true).await;
        let worn=insert_hangar(&f,t.module,1,true).await;
        let tied=insert_hangar(&f,t.module,1,true).await;
        let exhausted=insert_hangar(&f,t.module,1,true).await;
        let max=f.sde.repairable_ship.max_life();
        for (id,damage) in [(worn,max/2.0),(tied,max/2.0),(exhausted,max)] {
            assert!(service_life::set_if(&f.db,ItemId::new(id).unwrap(),None,damage).await.unwrap());
        }
        let container_type=f.sde.types.iter().find(|ty|ty.published==Some(true) && ty.group_id==Some(GROUP_CARGO_CONTAINER)).unwrap().type_id;
        let foreign=infinity_storage::dao::items::creation::rookie_ship(&f.db,container_type,outsider.character,f.station,FLAG_HANGAR).await.unwrap();
        let foreign_stock=infinity_storage::dao::items::transfers::insert(&f.db,t.module,outsider.character,foreign,FLAG_CARGO,1).await.unwrap();
        let corp=fixture::create_corporation(&f.db,outsider.character,f.station).await.unwrap();
        let office=infinity_storage::dao::items::transfers::insert(&f.db,TYPE_OFFICE,corp,f.station,FLAG_HANGAR,1).await.unwrap();
        corporation=Some((corp,office));
        fixture::create_office(&f.db,office,corp,f.station).await.unwrap();
        fixture::assign_corporation(&f.db,f.owner,corp,ROLE_HANGAR_CAN_QUERY_1).await.unwrap();
        f.client.session.apply(vec![("corpid",Value::Int(corp)),("corprole",Value::Int(0)),("rolesAtHQ",Value::Int(ROLE_HANGAR_CAN_QUERY_1))]);
        let corp_stock=infinity_storage::dao::items::transfers::insert(&f.db,t.module,corp,office,FLAG_CORP_SAG1,1).await.unwrap();
        let payload=[&[(FLAG_HI_SLOT_FIRST,i64::from(t.module))][..],&[][..],&[][..],&[][..],&[][..],&[][..]];
        let mut steps=vec![
            step("low_life_first",&f,t.ship,payload,&[],true,1,None,true,json!({"kind":"none"})),
            step("equal_life_tiebreak",&f,t.ship,payload,&[],true,1,None,true,json!({"kind":"none"})),
            step("default_item_order",&f,t.ship,payload,&[],true,1,None,false,json!({"kind":"none"})),
            step("depleted_stock_excluded",&f,t.ship,payload,&[],true,1,None,true,json!({"kind":"shortage","missing":[[t.module,1]],"failedShipID":null})),
            step("foreign_container",&f,t.ship,payload,&[],true,1,Some(foreign),false,Json::Null),
            step("corporate_no_take",&f,t.ship,payload,&[],true,1,Some(office),false,Json::Null),
            step("zero_ship_count",&f,t.ship,payload,&[],true,0,None,false,Json::Null),
            step("above_ship_count_policy",&f,t.ship,payload,&[],true,infinity_config::game().fitting.max_ships_per_request+1,None,false,Json::Null),
        ];
        for s in &mut steps[4..] {
            s.error=json!({"kind":"UserError","message":infinity_core::messages::MSG_CUSTOM_NOTIFY,
                "params":{"notify":infinity_core::messages::ITEM_NOT_AT_ORIGINAL_LOCATION}});
        }
        steps[5].error=json!({"kind":"UserError","message":infinity_core::messages::MSG_CUSTOM_NOTIFY,
            "params":{"notify":infinity_core::messages::NO_CORPORATION_HANGAR_TAKE_ROLE}});
        for s in &mut steps[6..] {
            s.error=json!({"kind":"UserError","message":infinity_core::messages::MSG_CUSTOM_NOTIFY,
                "params":{"notify":infinity_core::messages::inventory::FIT_REQUEST_INVALID}});
        }
        let mut capture=Capture::freeze("lifetime_selection_and_container_take_authority",&steps);
        for (index,id) in [worn,tied,pristine].into_iter().enumerate() {
            capture.call(&mut f.client,&steps[index]).await;
            let row=item_row(&f.db,id).await;
            assert_ne!(row.0,f.station); assert_eq!(row.1,FLAG_HI_SLOT_FIRST);
            assert_eq!(item_row(&f.db,exhausted).await.0,f.station);
            active(&f,original).await;
        }
        capture.call(&mut f.client,&steps[3]).await;
        assert_eq!(item_row(&f.db,exhausted).await.0,f.station);
        let refused_ids=[foreign,foreign_stock,corp_stock,exhausted,pristine,worn,tied,packaged];
        let before=crate::dao::tests::item_state(&f.db,&refused_ids).await.unwrap();
        for s in &steps[4..] { capture.call(&mut f.client,s).await; }
        assert_eq!(crate::dao::tests::item_state(&f.db,&refused_ids).await.unwrap(),before);
        active(&f,original).await; capture.finish();
    }).await;
    let db=f.db.clone();
    if let Some((corp,office))=corporation {
        let ids: Vec<i64>=db.query("SELECT item_id FROM game.items WHERE owner_id=$1",&[&corp]).await.unwrap().iter().map(|row|row.get("item_id")).collect();
        fixture::cleanup_corporation(&db,corp,&[f.owner,outsider.character],office).await.unwrap();
        assert!(crate::dao::tests::item_state(&db,&ids).await.unwrap().is_empty());
    }
    cleanup(f).await;
    let rows=fixture::capture_fixture_rows(&db,&[outsider],&[]).await.unwrap();
    fixture::cleanup(&db,outsider).await.unwrap(); fixture::assert_fixture_removed(&db,&rows).await.unwrap();
    if let Err(panic)=result { std::panic::resume_unwind(panic); }
}
