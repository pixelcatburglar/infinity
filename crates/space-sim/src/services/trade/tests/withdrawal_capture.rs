//! Real direct-trade PLEX withdrawal completion and physical-only cancellation.
//! Production account creation, selection, safety and trade APIs establish custody;
//! target calls retain raw results, complete Macho recipients and durable snapshots.
#[path = "../../inventory/tests/plex_capture.rs"]
pub(crate) mod capture;
use capture::*;
use infinity_core::{consts::*, messages};
use infinity_storage::dao::{items::loading::ItemQuery, trades};
use marshal::Value;
use serde_json::{json, Value as Json};

pub(crate) async fn prepare_trade(a:&mut Pilot,b:&mut Pilot)->i64 {
    assert!(a.ship > 0 && b.ship > 0, "selection provisioned owned hulls");
    rpc(&mut a.client,"trademgr","InitiateTrade",&[Value::Int(b.character)],None).await.unwrap();
    let trade=trades::open_for(&a.client.db,a.character).await.unwrap().unwrap();
    let manifest=infinity_service::values::keyval([("tradeContainerID",Value::Int(trade.id)),("money",Value::list([Value::Float(0.0),Value::Float(0.0)])),("tradeItems",Value::list([]))]);
    rpc(&mut a.client,"trademgr","MakeOffer",&[manifest],Some(trade.id)).await.unwrap();
    a.drain();b.drain();trade.id
}
fn plan_call(expected:&mut Vec<Json>,p:&Pilot,id:&str,service:&str,method:&str,args:Json,reply:Json,error:bool){
    expected.push(row(&format!("{id}.request"),"request",service,method,id,&[p.character],json!([args,{}])));
    let kind=if error{"error"}else{"response"};expected.push(row(&format!("{id}.{kind}"),kind,service,method,id,&[p.character],reply));
}
fn notice(expected:&mut Vec<Json>,id:&str,service:&str,event:&str,recipients:&[i64],value:Json){for &p in recipients{expected.push(row(&format!("{id}.{event}.{p}"),"notification",service,event,id,&[p],value.clone()));}}
fn manifest_json(a:&Pilot,trade:i64,id:&str,amount:i64)->Json{json!({"tradeContainerID":trade,"money":[0.0,0.0],"tradeItems":[item_wire(a,symbol("item",id),a.character,trade,amount,FLAG_HANGAR)]})}
async fn manifest(a:&Pilot,trade:i64)->Value {
    let items=infinity_service::items::load_items(&a.client.db,&a.client.sde,ItemQuery::Location(trade)).await.unwrap();
    infinity_service::values::keyval([("tradeContainerID",Value::Int(trade)),("money",Value::list([Value::Float(0.0),Value::Float(0.0)])),("tradeItems",Value::list(items.iter().map(infinity_service::items::item_row)))])
}
fn returned(after:&Json,trade:i64,owner:i64,station:i64,accepted:bool)->Json {
    let mut result=after.clone();result["escrow"]=json!([]);result["acceptance"][trade.to_string()]=json!([accepted,accepted]);
    for item in result["items"].as_array_mut().unwrap(){item["owner_id"]=json!(owner);item["location_id"]=json!(station);}result
}

#[tokio::test]
#[ignore = "requires dedicated real-SDE database; optional PLEX_WITHDRAWALS_CAPTURE_* receipt"]
async fn direct_trade_complete(){
    crate::tests::init_config();let db=crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let mut a=Pilot::new(&db,None,None).await;let mut b=Pilot::new(&db,Some(&a.client),Some(a.station)).await;
    let trade=prepare_trade(&mut a,&mut b).await;
    let outcome=crate::tests::catch_scenario(async {
        let before=snapshot(&[&a,&b],&[trade]).await;
        let args=vec![Value::Int(5),Value::Int(trade),Value::str("VaultToDirectTrade"),Value::None,Value::Int(b.character)];
        let mut expected=vec![];plan_withdrawal(&mut expected,&a,Some(&b),"complete.withdraw",&args,95);
        let staged=withdrawal_after(&before,&a,"complete.withdraw",5,trade,FLAG_HANGAR,Some(trade));
        let mut accepted=staged.clone();accepted["acceptance"][trade.to_string()]=json!([true,false]);
        let done=returned(&staged,trade,b.character,a.station,true);
        for (id,p) in [("complete.accept_a",&a),("complete.accept_b",&b)] {
            plan_call(&mut expected,p,id,"trademgr","MakeOffer",json!([manifest_json(&a,trade,"complete.withdraw",5)]),json!(true),false);
        }
        notice(&mut expected,"complete.accept_a","trademgr","OnTradeOffer",&[a.character,b.character],json!([trade,[true,false]]));
        notice(&mut expected,"complete.accept_b","trademgr","OnItemChange",&[a.character,b.character],json!([item_wire(&a,symbol("item","complete.withdraw"),b.character,a.station,5,FLAG_HANGAR),{IX_LOCATION_ID.to_string():trade,IX_OWNER_ID.to_string():a.character},null]));
        notice(&mut expected,"complete.accept_b","trademgr","OnTradeComplete",&[a.character,b.character],json!([trade,[symbol("item","complete.withdraw")]]));
        let mut capture=Capture::freeze("trade-complete",expected,json!({"authority":AUTHORITY,"before":{"complete":before},"expected_after":{"complete.withdraw":staged,"complete.accept_a":accepted,"complete.accept_b":done},"scenarios":[{"id":"complete","covers":["trade_complete"],"call_ids":["complete.withdraw","complete.accept_a","complete.accept_b"]}]}));
        capture.call(&mut a,Some(&mut b),&[trade],"complete.withdraw","invbroker","WithdrawPlexFromVault",&args,None).await.unwrap();
        let offer=manifest(&a,trade).await;
        capture.call(&mut a,Some(&mut b),&[trade],"complete.accept_a","trademgr","MakeOffer",&[offer.clone()],Some(trade)).await.unwrap();
        capture.call(&mut b,Some(&mut a),&[trade],"complete.accept_b","trademgr","MakeOffer",&[offer],Some(trade)).await.unwrap();
        assert_eq!(trades::get(&db,trade).await.unwrap().unwrap().state,"done");
        capture.finish();
    }).await;
    cleanup_trade(&db,trade).await;a.cleanup().await;b.cleanup().await;
    if let Err(panic)=outcome{std::panic::resume_unwind(panic)}
}
async fn cleanup_trade(db:&crate::db::Db,trade:i64){
    crate::scheduler::cancel(db,&format!("trade-timeout:{trade}")).await.unwrap();
    db.execute("DELETE FROM game.trade_items WHERE trade_id=$1",&[&trade]).await.unwrap();
    db.execute("DELETE FROM game.trades WHERE trade_id=$1",&[&trade]).await.unwrap();
    infinity_core::poison::lock_or_exit(super::state().lock()).remove(&trade);
}
async fn cancel_scene(db:&crate::db::Db,interrupted:bool){
    let mut a=Pilot::new(db,None,None).await;let mut b=Pilot::new(db,Some(&a.client),Some(a.station)).await;
    let trade=prepare_trade(&mut a,&mut b).await;
    let outcome=crate::tests::catch_scenario(async {
        let prefix=if interrupted{"interrupted"}else{"cancel"};let withdrawal=format!("{prefix}.withdraw");let refusal=format!("{prefix}.wrong");let abort=format!("{prefix}.abort");let closed=format!("{prefix}.closed");
        let before=snapshot(&[&a,&b],&[trade]).await;
        let args=vec![Value::Int(7),Value::Int(trade),Value::str("VaultToDirectTrade"),Value::None,Value::Int(b.character)];
        let mut wrong=args.clone();wrong[4]=Value::Int(a.character);
        let mut expected=vec![];plan_call(&mut expected,&a,&refusal,"invbroker","WithdrawPlexFromVault",project(&Value::Tuple(wrong.clone())),json!([messages::MSG_CUSTOM_NOTIFY,{"notify":messages::trade::TRADE_BUSY}]),true);
        plan_withdrawal(&mut expected,&a,Some(&b),&withdrawal,&args,93);
        let staged=withdrawal_after(&before,&a,&withdrawal,7,trade,FLAG_HANGAR,Some(trade));
        let cancelled=returned(&staged,trade,a.character,a.station,false);
        let (service,method,abort_args,reply)=if interrupted {("userSvc","UserLogOffCharacter",vec![],json!(true))}else{("trademgr","Abort",vec![],Json::Null)};
        plan_call(&mut expected,&b,&abort,service,method,json!([]),reply,false);
        let recipients=if interrupted{vec![a.character]}else{vec![a.character,b.character]};
        if interrupted {
            let departed=b.client.world.online_session(b.character).expect("departing trade guest online before logout");
            notice(&mut expected,&abort,service,"OnCharNoLongerInStation",&recipients,project(&Value::tuple([crate::services::presence::guest_record(&departed)])));
        }
        notice(&mut expected,&abort,service,"OnItemChange",&recipients,json!([item_wire(&a,symbol("item",&withdrawal),a.character,a.station,7,FLAG_HANGAR),{IX_LOCATION_ID.to_string():trade},null]));
        notice(&mut expected,&abort,service,"OnTradeCancel",&recipients,json!([trade]));
        plan_call(&mut expected,&a,&closed,"invbroker","WithdrawPlexFromVault",project(&Value::Tuple(args.clone())),json!([messages::MSG_CUSTOM_NOTIFY,{"notify":messages::trade::TRADE_BUSY}]),true);
        let mut after=serde_json::Map::new();after.insert(refusal.clone(),before.clone());after.insert(withdrawal.clone(),staged);after.insert(abort.clone(),cancelled.clone());after.insert(closed.clone(),cancelled);
        let covers=if interrupted{vec!["interrupted","closed_trade"]}else{vec!["trade_cancel","wrong_counterparty","closed_trade"]};
        let mut capture=Capture::freeze(prefix,expected,json!({"authority":AUTHORITY,"before":{prefix:before},"expected_after":after,"scenarios":[{"id":prefix,"covers":covers,"call_ids":[refusal,withdrawal,abort,closed]}]}));
        assert!(capture.call(&mut a,Some(&mut b),&[trade],&refusal,"invbroker","WithdrawPlexFromVault",&wrong,None).await.is_err());
        capture.call(&mut a,Some(&mut b),&[trade],&withdrawal,"invbroker","WithdrawPlexFromVault",&args,None).await.unwrap();
        capture.call(&mut b,Some(&mut a),&[trade],&abort,service,method,&abort_args,if interrupted{None}else{Some(trade)}).await.unwrap();
        assert!(capture.call(&mut a,Some(&mut b),&[trade],&closed,"invbroker","WithdrawPlexFromVault",&args,None).await.is_err());
        assert_eq!(trades::get(db,trade).await.unwrap().unwrap().state,"cancelled");
        capture.finish();
    }).await;
    cleanup_trade(db,trade).await;a.cleanup().await;b.cleanup().await;
    if let Err(panic)=outcome{std::panic::resume_unwind(panic)}
}
#[tokio::test]
#[ignore = "requires dedicated real-SDE database; optional PLEX_WITHDRAWALS_CAPTURE_* receipt"]
async fn direct_trade_cancel(){
    crate::tests::init_config();let db=crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    cancel_scene(&db,false).await;cancel_scene(&db,true).await;
}
