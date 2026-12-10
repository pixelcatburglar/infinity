//! Real NPC-station and owned-ship PLEX withdrawals, capacity/access refusal
//! and the preserved four-argument market call, with startup SDE and real selection.
use crate::services::trade::withdrawal_capture::capture::*;
use infinity_core::{consts::*, messages};
use infinity_storage::dao::items::loading::ItemQuery;
use marshal::Value;
use serde_json::{json, Value as Json};

fn args(amount:i64,location:i64,flag:i32)->Vec<Value>{vec![Value::Int(amount),Value::Int(location),Value::str("VaultToInventory"),Value::Int(i64::from(flag)),Value::None]}
fn refusal(expected:&mut Vec<Json>,p:&Pilot,id:&str,args:&[Value],error:Json){
    expected.push(row(&format!("{id}.request"),"request","invbroker","WithdrawPlexFromVault",id,&[p.character],json!([project(&Value::Tuple(args.to_vec())),{}])));
    expected.push(row(&format!("{id}.error"),"error","invbroker","WithdrawPlexFromVault",id,&[p.character],error));
}
#[tokio::test]
#[ignore = "requires dedicated real-SDE database; optional PLEX_WITHDRAWALS_CAPTURE_* receipt"]
async fn station_ship_withdrawals(){
    crate::tests::init_config();let db=crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let mut a=Pilot::new(&db,None,None).await;let mut b=Pilot::new(&db,Some(&a.client),Some(a.station)).await;
    // Selecting the second pilot also notifies the already-online first pilot.
    a.drain();b.drain();
    let outcome=crate::tests::catch_scenario(async {
        let before=snapshot(&[&a,&b],&[]).await;
        let capacity=match crate::services::inventory::hold_storage::effective(&db,&a.client.sde,a.character,a.ship,FLAG_CARGO).await.unwrap(){crate::services::inventory::holds::CapacityLimit::Finite(capacity)=>capacity,_=>panic!("rookie cargo must have finite real capacity")};
        let volume=a.client.sde.types.get(TYPE_PLEX).unwrap().volume.unwrap();assert!(volume>0.0);
        let excessive=(capacity/volume).ceil() as i64+1;
        let station=args(3,a.station,FLAG_HANGAR);let docked=args(2,a.ship,FLAG_CARGO);let space=args(2,a.ship,FLAG_CARGO);
        let full=args(excessive,a.ship,FLAG_CARGO);let foreign=args(1,b.ship,FLAG_CARGO);
        let market=vec![Value::Int(1),Value::Int(a.station),Value::str("VaultToMarket"),Value::Int(i64::from(FLAG_HANGAR))];
        let mut expected=vec![];
        plan_withdrawal(&mut expected,&a,None,"station",&station,97);
        plan_withdrawal(&mut expected,&a,None,"docked",&docked,95);
        refusal(&mut expected,&a,"capacity",&full,json!([messages::MSG_NOT_ENOUGH_CARGO_SPACE,{"available":capacity-2.0*volume,"volume":excessive as f64*volume}]));
        refusal(&mut expected,&a,"access",&foreign,json!([messages::MSG_CUSTOM_NOTIFY,{"notify":messages::ITEM_NOT_AT_ORIGINAL_LOCATION}]));
        plan_withdrawal(&mut expected,&a,None,"market",&market,94);
        plan_withdrawal(&mut expected,&a,None,"space",&space,92);
        let station_after=withdrawal_after(&before,&a,"station",3,a.station,FLAG_HANGAR,None);
        let docked_after=withdrawal_after(&station_after,&a,"docked",2,a.ship,FLAG_CARGO,None);
        let market_after=withdrawal_after(&docked_after,&a,"market",1,a.station,FLAG_HANGAR,None);
        let space_after=withdrawal_after(&market_after,&a,"space",2,a.ship,FLAG_CARGO,None);
        let mut capture=Capture::freeze("station-ship",expected,json!({"authority":AUTHORITY,"before":{"ordinary":before},"expected_after":{"station":station_after,"docked":docked_after,"capacity":docked_after,"access":docked_after,"market":market_after,"space":space_after},"scenarios":[{"id":"ordinary","covers":["station","ship","capacity_refusal","access_refusal","market_four_args"],"call_ids":["station","docked","capacity","access","market","space"],"capacity":capacity,"plex_volume":volume,"capacity_quantity":excessive}]}));
        capture.call(&mut a,Some(&mut b),&[],"station","invbroker","WithdrawPlexFromVault",&station,None).await.unwrap();
        capture.call(&mut a,Some(&mut b),&[],"docked","invbroker","WithdrawPlexFromVault",&docked,None).await.unwrap();
        assert!(capture.call(&mut a,Some(&mut b),&[],"capacity","invbroker","WithdrawPlexFromVault",&full,None).await.is_err());
        assert!(capture.call(&mut a,Some(&mut b),&[],"access","invbroker","WithdrawPlexFromVault",&foreign,None).await.is_err());
        capture.call(&mut a,Some(&mut b),&[],"market","invbroker","WithdrawPlexFromVault",&market,None).await.unwrap();
        // A genuine station departure publishes the selected hull, fit and cargo;
        // this is fixture travel, not a SQL edit or a fabricated actor membership.
        rpc(&mut a.client,"ship","Undock",&[],None).await.unwrap();a.drain();b.drain();
        capture.call(&mut a,Some(&mut b),&[],"space","invbroker","WithdrawPlexFromVault",&space,None).await.unwrap();
        let system=a.client.session.int("solarsystemid").unwrap();let ship=a.ship;
        let rows=infinity_service::items::load_items(&db,&a.client.sde,ItemQuery::LocationFlags(ship,&[FLAG_CARGO])).await.unwrap();
        let projected=a.client.world.with(system,move |actor|{let mut rows=rows;actor.project_cargo(ship,&mut rows).unwrap();rows}).await.unwrap();
        capture.effective_cargo=json!(projected.iter().map(|item|project(&infinity_service::items::item_row(item))).collect::<Vec<_>>());capture.save();
        assert_eq!(projected.iter().filter(|i|i.type_id==TYPE_PLEX).map(|i|i.quantity).sum::<i64>(),4,"effective cargo after committed manual withdrawal");
        capture.finish();
    }).await;
    a.cleanup().await;b.cleanup().await;
    if let Err(panic)=outcome{std::panic::resume_unwind(panic)}
}
