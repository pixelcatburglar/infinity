//! Real ALSC station player flows and an independently authored wire oracle.
//! Mirrors invCache, menuFunctions and AuditLogSecureContainerLogViewer using
//! game.items, game.secure_containers and game.alsc_logs. Space deployment is
//! covered by the ship service scenario; no native-client execution is implied.
#[path = "alsc_capture.rs"]
mod capture;
use capture::*;
use infinity_core::{consts::*, messages};
use infinity_service::{call::{CallError, CallResult}, values::value_field};
use marshal::Value;
use serde_json::{json, Value as Json};
use crate::services::{tests::fixture, inventory::CONTAINER_HANGAR};

fn assert_error(result: CallResult, message: &str) {
    assert!(matches!(result,Err(CallError::User{msg,..}) if msg==message),"expected {message}");
}
fn notify(id: &str, method: &str, bound: i64, args: Json, text: &str) -> Json {
    err(id,method,bound,args,"CustomNotify",json!({"notify":text}))
}
fn hangar(mut record: Json, station: i64, owner: i64) -> Json {
    record["bound"]=json!([station,CONTAINER_HANGAR,owner]);record
}
fn repackage(id: &str, f: &Station, item: i64, text: &str) -> Json {
    let mut p=notify(id,"RepackageItems",0,json!([{"$dict":[[f.station,[[item,f.station]]]]}]),text);
    p["service"]=json!("repackagingSvc");p["bound"]=Json::Null;p
}
fn trash(id: &str, f: &Station, item: i64, text: &str) -> Json {
    let mut p=notify(id,"TrashItems",0,json!([[item],f.station]),text);
    p["service"]=json!("invbroker");p["bound"]=json!([f.station,GROUP_STATION]);p
}
fn assembly(f: &Station) -> Json {
    custom("assemble","invbroker","AssembleCargoContainer",json!([f.station,GROUP_STATION]),json!([f.container,null,0.0]),Json::Null)
}
fn log_rows(value: &Value) -> Vec<Json> {
    let header=value_field(value,"header").unwrap().items().unwrap();
    assert_eq!(header.iter().map(|v|v.as_text().unwrap().into_owned()).collect::<Vec<_>>(),COLUMNS);
    value_field(value,"lines").unwrap().items().unwrap().iter().map(|line| {
        let values=line.items().unwrap();assert_eq!(values.len(),COLUMNS.len());
        Json::Object(COLUMNS.iter().zip(values).map(|(key,value)|(key.to_string(),json!(value.as_int().expect("integer log field")))).collect())
    }).collect()
}
fn assert_logs(actual: &[Json], expected: &[Json]) {
    assert_eq!(actual.len(),expected.len());
    let mut previous=0;
    for (a,e) in actual.iter().zip(expected) {
        let id=a["logID"].as_i64().unwrap();assert!(id>previous);previous=id;
        assert!(a["logDate"].as_i64().unwrap()>0);
        for key in COLUMNS.into_iter().filter(|key|!matches!(*key,"logID"|"logDate")) {assert_eq!(a[key],e[key],"log {key}");}
    }
}
async fn persisted(f: &Station, expected: &[Json]) {
    let rows=f.client.db.query("SELECT action_id,status,arg1,arg2 FROM game.alsc_logs WHERE container_id=$1 ORDER BY log_id", &[&f.container]).await.unwrap();
    assert_eq!(rows.len(),expected.len(),"independently persisted event count");
    for (row,event) in rows.iter().zip(expected) {
        assert_eq!(i64::from(row.get::<_,i32>("action_id")),event["actionID"].as_i64().unwrap());
        assert_eq!(i64::from(row.get::<_,i32>("status")),event["status"].as_i64().unwrap());
        assert_eq!(row.get::<_,i64>("arg1"),event["arg1"].as_i64().unwrap());
        assert_eq!(row.get::<_,i64>("arg2"),event["arg2"].as_i64().unwrap());
    }
}
async fn invoke(c: &mut Capture, f: &mut Station, id: &str) -> Value {c.call(f,id,None).await.unwrap()}
async fn package_refusal(c: &mut Capture, f: &mut Station, id: &str, item: i64) {
    let args=vec![Value::Dict(vec![(Value::Int(f.station),Value::list([Value::tuple([Value::Int(item),Value::Int(f.station)])]))])];
    assert_error(c.call(f,id,Some(args)).await,"CustomNotify");
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with real SDE; run exact test in its own process"]
async fn personal_password_lock_audit_pagination_and_cold_recovery() {
    let mut f=Station::new().await;
    let result=crate::tests::catch_scenario(async {
        let root=f.container;let item=f.item;let station=f.station;let owner=f.rows.character;
        let mut events=vec![];
        let event=|action,status,arg1,arg2|log(&f,owner,station,FLAG_HANGAR,action,status,arg1,arg2);
        events.extend([event(1,1,owner,i64::from(f.container_type)),event(5,1,1,0),event(5,1,2,0),
            event(9,0,1,0),event(9,0,2,0),event(9,1,2,0),event(10,1,0,31),event(9,1,1,0),
            event(6,1,i64::from(f.type_id),2),event(8,1,i64::from(f.type_id),2),event(7,1,i64::from(f.type_id),2),
            event(8,1,i64::from(f.type_id),2),event(4,1,i64::from(f.type_id),2),event(9,1,2,0),event(10,1,31,15),
            event(9,1,1,0),event(6,1,i64::from(f.type_id),2),event(7,1,i64::from(f.type_id),2)]);
        // More than one viewer page, produced solely by real player lock actions.
        for _ in 0..26 {events.extend([event(8,1,i64::from(f.type_id),2),event(7,1,i64::from(f.type_id),2)]);}
        let mut plan=vec![assembly(&f),ok("config-initial","ALSCConfigGet",root,json!([]),json!(0)),
            ok("set-general","SetPassword",root,json!([1,null,"general-pass"]),Json::Null),
            ok("set-config","SetPassword",root,json!([2,null,"config-pass"]),Json::Null),
            err("config-denied","ALSCConfigSet",root,json!([31]),"SCConfigPasswordRequired",json!({})),
            err("wrong-general","EnterPassword",root,json!([1,"wrong-pass"]),"SCGeneralPasswordRequired",json!({})),
            err("wrong-config","EnterPassword",root,json!([2,"wrong-pass"]),"SCConfigPasswordRequired",json!({})),
            ok("enter-config","EnterPassword",root,json!([2,"config-pass"]),Json::Null),
            ok("config-full","ALSCConfigSet",root,json!([31]),Json::Null),ok("config-get","ALSCConfigGet",root,json!([]),json!(31)),
            err("open-denied","List",root,json!([]),"SCGeneralPasswordRequired",json!({})),
            err("log-denied","ALSCLogGet",root,json!([null,1,1]),"SCGeneralPasswordRequired",json!({})),
            err("lock-password-denied","ALSCLockItems",root,json!([[item]]),"SCGeneralPasswordRequired",json!({})),
            err("unlock-password-denied","ALSCUnlockItems",root,json!([[item]]),"SCGeneralPasswordRequired",json!({})),
            ok("enter-general","EnterPassword",root,json!([1,"general-pass"]),Json::Null),
            ok("add","Add",root,json!([item,station]),json!(item)),
            hangar(notify("locked-move","Add",CONTAINER_HANGAR,json!([item,root]),messages::inventory::ALSC_ITEM_LOCKED),station,owner),
            hangar(notify("locked-multi-move","MultiAdd",CONTAINER_HANGAR,json!([[item],root]),messages::inventory::ALSC_ITEM_LOCKED),station,owner),
            trash("locked-destroy",&f,item,messages::inventory::ALSC_ITEM_LOCKED),
            repackage("locked-repackage",&f,item,messages::inventory::ALSC_ITEM_LOCKED),
            repackage("nonempty-repackage",&f,root,messages::inventory::ALSC_NOT_EMPTY),
            trash("nonempty-destroy",&f,root,messages::inventory::ALSC_NOT_EMPTY),
            ok("unlock","ALSCUnlockItems",root,json!([[item]]),Json::Null),ok("lock","ALSCLockItems",root,json!([[item]]),Json::Null),
            ok("unlock-remove","ALSCUnlockItems",root,json!([[item]]),Json::Null),
            hangar(ok("remove","Add",CONTAINER_HANGAR,json!([item,root]),json!(item)),station,owner),
            ok("enter-config-unlocked","EnterPassword",root,json!([2,"config-pass"]),Json::Null),
            ok("config-unlocked","ALSCConfigSet",root,json!([15]),Json::Null),
            ok("enter-general-unlocked","EnterPassword",root,json!([1,"general-pass"]),Json::Null),
            ok("multi-add","MultiAdd",root,json!([[item],station]),Json::Null),
            ok("lock-again","ALSCLockItems",root,json!([[item]]),Json::Null)];
        for n in 0..26 {for (suffix,method) in [("unlock","ALSCUnlockItems"),("lock","ALSCLockItems")] {
            plan.push(ok(&format!("churn-{n}-{suffix}"),method,root,json!([[item]]),Json::Null));
        }}
        plan.extend([
            notify("retrieve-general","RetrievePassword",root,json!([1]),messages::inventory::ALSC_PASSWORD_IRRECOVERABLE),
            notify("retrieve-config","RetrievePassword",root,json!([2]),messages::inventory::ALSC_PASSWORD_IRRECOVERABLE),
            ok("page-first","ALSCLogGet",root,json!([null,1,1]),json!({"$logs":events[..50]})),
            ok("page-next","ALSCLogGet",root,json!([null,{"$cursor":"page-first.maxLogID"},1]),json!({"$logs":events[50..]})),
            ok("page-back","ALSCLogGet",root,json!([null,{"$cursor":"page-next.minLogID"},0]),json!({"$logs":events[..50]})),
            ok("cold-config","ALSCConfigGet",root,json!([]),json!(15)),
            err("cold-log-denied","ALSCLogGet",root,json!([null,1,1]),"SCGeneralPasswordRequired",json!({})),
            ok("cold-enter","EnterPassword",root,json!([1,"general-pass"]),Json::Null),
            ok("cold-page","ALSCLogGet",root,json!([null,1,1]),json!({"$logs":events[..50]})),
        ]);
        let mut capture=Capture::new("personal",f.metadata(),plan);
        invoke(&mut capture,&mut f,"assemble").await;
        assert_eq!(invoke(&mut capture,&mut f,"config-initial").await,Value::Int(0));
        invoke(&mut capture,&mut f,"set-general").await;invoke(&mut capture,&mut f,"set-config").await;
        f.reconnect().await;
        for (id,message) in [("config-denied","SCConfigPasswordRequired"),("wrong-general","SCGeneralPasswordRequired"),("wrong-config","SCConfigPasswordRequired")] {
            assert_error(capture.call(&mut f,id,None).await,message);
        }
        // The failed EnterPassword transaction must not roll its audit row back.
        persisted(&f,&events[..5]).await;
        invoke(&mut capture,&mut f,"enter-config").await;invoke(&mut capture,&mut f,"config-full").await;
        assert_eq!(invoke(&mut capture,&mut f,"config-get").await,Value::Int(CONFIG));
        for id in ["open-denied","log-denied","lock-password-denied","unlock-password-denied"] {assert_error(capture.call(&mut f,id,None).await,"SCGeneralPasswordRequired");}
        invoke(&mut capture,&mut f,"enter-general").await;
        invoke(&mut capture,&mut f,"add").await;assert_eq!(f.state().await,(root,LOCKED,2));capture.item_notice("add",item,FLAG_HANGAR,LOCKED);
        for id in ["locked-move","locked-multi-move","locked-destroy"] {assert_error(capture.call(&mut f,id,None).await,"CustomNotify");assert_eq!(f.state().await,(root,LOCKED,2));}
        package_refusal(&mut capture,&mut f,"locked-repackage",item).await;
        package_refusal(&mut capture,&mut f,"nonempty-repackage",root).await;
        assert_error(capture.call(&mut f,"nonempty-destroy",None).await,"CustomNotify");assert_eq!(f.state().await,(root,LOCKED,2));
        invoke(&mut capture,&mut f,"unlock").await;assert_eq!(f.state().await,(root,UNLOCKED,2));capture.item_notice("unlock",item,LOCKED,UNLOCKED);
        invoke(&mut capture,&mut f,"lock").await;assert_eq!(f.state().await,(root,LOCKED,2));capture.item_notice("lock",item,UNLOCKED,LOCKED);
        invoke(&mut capture,&mut f,"unlock-remove").await;invoke(&mut capture,&mut f,"remove").await;assert_eq!(f.state().await,(station,FLAG_HANGAR,2));
        invoke(&mut capture,&mut f,"enter-config-unlocked").await;invoke(&mut capture,&mut f,"config-unlocked").await;
        invoke(&mut capture,&mut f,"enter-general-unlocked").await;invoke(&mut capture,&mut f,"multi-add").await;assert_eq!(f.state().await,(root,UNLOCKED,2));
        invoke(&mut capture,&mut f,"lock-again").await;
        for n in 0..26 {for suffix in ["unlock","lock"] {invoke(&mut capture,&mut f,&format!("churn-{n}-{suffix}")).await;}}
        persisted(&f,&events).await;
        for id in ["retrieve-general","retrieve-config"] {assert_error(capture.call(&mut f,id,None).await,"CustomNotify");}
        persisted(&f,&events).await;
        let first=log_rows(&invoke(&mut capture,&mut f,"page-first").await);assert_logs(&first,&events[..50]);
        let max=first.last().unwrap()["logID"].as_i64().unwrap();
        let next=log_rows(&capture.call(&mut f,"page-next",Some(vec![Value::None,Value::Int(max),Value::Int(1)])).await.unwrap());assert_logs(&next,&events[50..]);
        let min=next.first().unwrap()["logID"].as_i64().unwrap();
        let back=log_rows(&capture.call(&mut f,"page-back",Some(vec![Value::None,Value::Int(min),Value::Int(0)])).await.unwrap());assert_eq!(back,first);
        let db=crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
        f.reconnect().await;f.client.db=db;
        assert_eq!(invoke(&mut capture,&mut f,"cold-config").await,Value::Int(15));
        assert_error(capture.call(&mut f,"cold-log-denied",None).await,"SCGeneralPasswordRequired");
        invoke(&mut capture,&mut f,"cold-enter").await;
        assert_eq!(log_rows(&invoke(&mut capture,&mut f,"cold-page").await),first);
        events.push(log(&f,owner,station,FLAG_HANGAR,9,1,1,0));persisted(&f,&events).await;
        let protection=infinity_storage::dao::items::secure_containers::get(&f.client.db,root).await.unwrap().unwrap();
        assert_ne!(protection.general.unwrap().as_slice(),b"general-pass");assert_ne!(protection.configuration.unwrap().as_slice(),b"config-pass");
        assert_eq!(f.state().await,(root,LOCKED,2));capture.finish();
    }).await;
    f.cleanup().await;if let Err(panic)=result {std::panic::resume_unwind(panic);}
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with real SDE; run exact test in its own process"]
async fn corporate_office_equipment_and_hangar_authority() {
    let mut f=Station::new().await;
    let db=f.client.db.clone();let ceo=fixture::create(&db).await.unwrap();
    let corp=fixture::create_corporation(&db,ceo.character,f.station).await.unwrap();
    let office=infinity_storage::dao::items::transfers::insert(&db,infinity_core::consts::TYPE_OFFICE,corp,f.station,FLAG_HANGAR,1).await.unwrap();
    fixture::create_office(&db,office,corp,f.station).await.unwrap();
    db.execute("UPDATE game.items SET owner_id=$2,location_id=$3,flag_id=$4 WHERE item_id=ANY($1)", &[&vec![f.container,f.item],&corp,&office,&FLAG_CORP_SAG1]).await.unwrap();
    let hangar=ROLE_HANGAR_CAN_QUERY_1|ROLE_HANGAR_CAN_TAKE_1;
    fixture::assign_corporation(&db,f.rows.character,corp,hangar|EQUIPMENT).await.unwrap();
    f.client.session.apply(vec![("corpid",Value::Int(corp)),("corprole",Value::Int(hangar|EQUIPMENT))]);
    let result=crate::tests::catch_scenario(async {
        let root=f.container;let item=f.item;let owner=f.rows.character;
        let event=|action,arg1,arg2|log(&f,corp,office,FLAG_CORP_SAG1,action,1,arg1,arg2);
        let events=vec![event(1,corp,i64::from(f.container_type)),event(10,0,16),event(6,i64::from(f.type_id),2),event(8,i64::from(f.type_id),2),event(7,i64::from(f.type_id),2)];
        // UE_OWNERID=2 is the client's owner-name formatting tag.
        let mut plan=vec![assembly(&f),
            err("config-denied","ALSCConfigSet",root,json!([16]),"PermissionDeniedNeedEquipRole",json!({"corp":[2,corp]})),
            err("lock-denied","ALSCLockItems",root,json!([[item]]),"PermissionDeniedNeedEquipRole",json!({"corp":[2,corp]})),
            err("unlock-denied","ALSCUnlockItems",root,json!([[item]]),"PermissionDeniedNeedEquipRole",json!({"corp":[2,corp]})),
            err("log-denied","ALSCLogGet",root,json!([null,1,1]),"PermissionDeniedNeedEquipRole",json!({"corp":[2,corp]})),
            ok("config-set","ALSCConfigSet",root,json!([16]),Json::Null),
            ok("config-get","ALSCConfigGet",root,json!([]),json!(16)),ok("add","Add",root,json!([item,office]),json!(item)),
            ok("unlock","ALSCUnlockItems",root,json!([[item]]),Json::Null),ok("lock","ALSCLockItems",root,json!([[item]]),Json::Null),
            ok("log","ALSCLogGet",root,json!([null,1,1]),json!({"$logs":events})),
            notify("retrieve","RetrievePassword",root,json!([1]),messages::inventory::ALSC_PASSWORD_IRRECOVERABLE),
            notify("hangar-log-denied","ALSCLogGet",root,json!([null,1,1]),messages::ITEM_NOT_AT_ORIGINAL_LOCATION)];
        // Exact ordinary custody refusal; neither EquipmentConfig nor an old
        // open inventory grants authority over a different corporation.
        for (id,method,args) in [("foreign-config","ALSCConfigSet",json!([0])),("foreign-log","ALSCLogGet",json!([null,1,1]))] {
            plan.push(notify(id,method,root,args,messages::ITEM_NOT_AT_ORIGINAL_LOCATION));
        }
        let mut metadata=f.metadata();metadata["corporation"]=json!(corp);metadata["office"]=json!(office);metadata["owner"]=json!(owner);
        let mut capture=Capture::new("corporate",metadata,plan);
        invoke(&mut capture,&mut f,"assemble").await;
        fixture::assign_corporation(&db,owner,corp,hangar).await.unwrap();f.client.session.apply(vec![("corprole",Value::Int(hangar))]);
        for id in ["config-denied","lock-denied","unlock-denied","log-denied"] {assert_error(capture.call(&mut f,id,None).await,"PermissionDeniedNeedEquipRole");}
        persisted(&f,&events[..1]).await;
        fixture::assign_corporation(&db,owner,corp,hangar|EQUIPMENT).await.unwrap();f.client.session.apply(vec![("corprole",Value::Int(hangar|EQUIPMENT))]);
        invoke(&mut capture,&mut f,"config-set").await;assert_eq!(invoke(&mut capture,&mut f,"config-get").await,Value::Int(16));
        invoke(&mut capture,&mut f,"add").await;assert_eq!(f.state().await,(root,LOCKED,2));
        invoke(&mut capture,&mut f,"unlock").await;capture.item_notice("unlock",item,LOCKED,UNLOCKED);
        invoke(&mut capture,&mut f,"lock").await;capture.item_notice("lock",item,UNLOCKED,LOCKED);
        assert_logs(&log_rows(&invoke(&mut capture,&mut f,"log").await),&events);
        assert_error(capture.call(&mut f,"retrieve",None).await,"CustomNotify");persisted(&f,&events).await;
        fixture::assign_corporation(&db,owner,corp,EQUIPMENT).await.unwrap();f.client.session.apply(vec![("corprole",Value::Int(EQUIPMENT))]);
        assert_error(capture.call(&mut f,"hangar-log-denied",None).await,"CustomNotify");persisted(&f,&events).await;
        fixture::assign_corporation(&db,owner,1,0).await.unwrap();f.client.session.apply(vec![("corpid",Value::Int(1)),("corprole",Value::Int(0))]);
        for id in ["foreign-config","foreign-log"] {assert_error(capture.call(&mut f,id,None).await,"CustomNotify");}
        persisted(&f,&events).await;assert_eq!(f.state().await,(root,LOCKED,2));capture.finish();
    }).await;
    fixture::cleanup_corporation(&db,corp,&[f.rows.character],office).await.unwrap();
    fixture::cleanup(&db,ceo).await.unwrap();f.cleanup().await;
    if let Err(panic)=result {std::panic::resume_unwind(panic);}
}
