//! Real contractProxy auction cents, refunds, settlement and wallet journal consumption.
//! Captures root-dispatch marshal evidence against a pre-action independent oracle;
//! this does not claim TCP delivery or graphical client execution.
use super::super::*;
use super::corporate_fixture as f;
use crate::services::tests::journal::{Capture, plan_call, scalar};
use infinity_core::consts::{OWNER_SCC, FILETIME_MINUTE};
use serde_json::{json, Value as Json};

const EXACT: &str = "services::contracts::lifecycle::tests::precision::auction_exact_cents_refunds_and_settlement";

fn journal_oracle(id: i64, date: [i64; 2], rows: &[(i32, i64, i64, f64, f64)]) -> Json {
    json!({"type":"list","items":rows.iter().map(|&(kind,from,to,amount,balance)| json!({"type":"keyval","fields":[
        ["transactionID",{"type":"int","min":1,"max":i64::MAX}],
        ["transactionDate",{"type":"int","min":date[0],"max":date[1]}],
        ["entryTypeID",scalar("int",json!(kind))], ["ownerID1",scalar("int",json!(from))],
        ["ownerID2",scalar("int",json!(to))], ["referenceID",scalar("int",json!(id))],
        ["amount",scalar("float",json!(amount))], ["balance",scalar("float",json!(balance))],
        ["description",scalar("text",json!(""))]
    ]})).collect::<Vec<_>>()})
}

async fn wallet(db: &Db, corp: i64, key: i32) -> String {
    db.query_one("SELECT balance::text AS balance FROM game.corp_wallets WHERE corporation_id=$1 AND account_key=$2", &[&corp,&key]).await.unwrap().get("balance")
}

#[tokio::test]
#[ignore = "requires a dedicated exclusively locked test database with SDE"]
async fn auction_exact_cents_refunds_and_settlement() {
    crate::tests::init_config();
    let db = Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = Arc::new(crate::sde::load(&db).await.unwrap());
    let station = sde.map.stations().find(|s| s.type_id.is_some() && s.solar_system_id.is_some()).unwrap();
    let (start, system, station_type) = (station.station_id, station.solar_system_id.unwrap(), i32::try_from(station.type_id.unwrap()).unwrap());
    let item_type = sde.types.iter().find(|t| t.type_id > 0 && t.category_id == Some(infinity_core::consts::CATEGORY_CHARGE) && t.published == Some(true)).unwrap().type_id;
    // Every contract reference used by production must be an existing client accounting type.
    for kind in [63,64,65,66,67,68,69,70,71,72,73,74,77,78,79,80,81,82,83,84] {
        assert!(sde.accounting.iter().any(|entry| entry.id == kind), "missing accounting type {kind}");
    }
    let issuer = f::setup(&db,start,station_type).await;
    let first = f::setup(&db,start,station_type).await;
    let second = f::setup(&db,start,station_type).await;
    let task_db = db.clone();
    let result = tokio::spawn(async move {
        let db = task_db;
        let (mut seller, _p1) = crate::services::tests::client(db.clone(),issuer.actor.character).await;
        let (mut bidder, _p2) = crate::services::tests::client(db.clone(),first.actor.character).await;
        let (mut rival, _p3) = crate::services::tests::client(db.clone(),second.actor.character).await;
        let key = ACCOUNT_CASH + 1;
        for (client, corp) in [(&mut seller,issuer),(&mut bidder,first),(&mut rival,second)] {
            f::session(client,corp,start,system,key);
        }
        let root = transfers::insert(&db,item_type,issuer.id,start,f::DELIVERIES,1).await.unwrap();
        // The exact fixture owns its database lock. Predict without allocating a production ID,
        // then freeze both later request arguments and the creation response before any RPC.
        let sequence = db.query_one("SELECT last_value,is_called FROM game.contracts_contract_id_seq", &[]).await.unwrap();
        let id = sequence.get::<_,i64>("last_value") + i64::from(sequence.get::<_,bool>("is_called"));
        let now = infinity_core::time::filetime_now();
        let date = [now, now + 10 * FILETIME_MINUTE];
        let payload = f::payload(TYPE_AUCTION,start,0,f::DELIVERIES,root,10.01,0.0,20.03);
        let payload_json = json!({"contractType":TYPE_AUCTION,"startStationID":start,"destinationID":0,
            "startStationDivision":f::DELIVERIES,"minutesExpire":1440,"numDays":1,
            "price":10.01,"reward":0.0,"collateral":20.03,"forCorp":true,
            "itemList":[[root,1]],"requestItemTypeList":[]});
        let mut plan = vec![];
        plan_call(&mut plan,"create",issuer.actor.character,"contractProxy","CreateContract",json!([payload_json]),json!({"type":"list","items":[scalar("int",json!(id))]}));
        for (name, actor, value) in [("first-bid",first.actor.character,10.01),("outbid",second.actor.character,10.02),("buyout",first.actor.character,20.03)] {
            plan_call(&mut plan,name,actor,"contractProxy","PlaceBid",json!([id,value,true]),scalar("bool",json!(true)));
        }
        let seller_rows = [(73,issuer.id,OWNER_SCC,-10_000.0,980_020.03),(82,OWNER_SCC,issuer.id,100_000.0,990_020.03),
            (67,first.id,issuer.id,20.03,890_020.03),(81,issuer.id,OWNER_SCC,-100_000.0,890_000.0),(80,issuer.id,OWNER_SCC,-10_000.0,990_000.0)];
        let first_rows = [(77,first.id,issuer.id,-20.03,999_979.97),(64,issuer.id,first.id,10.01,1_000_000.0),(77,first.id,issuer.id,-10.01,999_989.99)];
        let second_rows = [(64,issuer.id,second.id,10.02,1_000_000.0),(77,second.id,issuer.id,-10.02,999_989.98)];
        for (name, actor, rows) in [("seller-journal",issuer.actor.character,seller_rows.as_slice()),("bidder-journal",first.actor.character,first_rows.as_slice()),("rival-journal",second.actor.character,second_rows.as_slice())] {
            plan_call(&mut plan,name,actor,"account","GetTransactions",json!([key,null,null,true]),journal_oracle(id,date,rows));
        }
        let expected_state = json!({"contract_id":id,"status":STATUS_FINISHED,"acceptor":first.id,"price":"10.01","buyout":"20.03","deposit":"0.00",
            "bids":["10.01","10.02","20.03"],"seller":"980020.03","first":"999979.97","second":"1000000.00","owner":first.id,"location":start,
            "journal":[[80,"-10000.00","990000.00"],[81,"-100000.00","890000.00"],[77,"-10.01","999989.99"],
                [77,"-10.02","999989.98"],[64,"10.01","1000000.00"],[77,"-20.03","999979.97"],[64,"10.02","1000000.00"],
                [67,"20.03","890020.03"],[82,"100000.00","990020.03"],[73,"-10000.00","980020.03"]]});
        plan.push(json!({"id":"settled-cents","kind":"state","stream":issuer.actor.character.to_string(),"observed":expected_state}));
        let mut capture = Capture::freeze(crate::services::tests::journal::WALLET,"contract-precision",EXACT,plan);
        let created = capture.call(&mut seller,"create","contractProxy","CreateContract",&[payload],None).await.unwrap();
        assert_eq!(created,Value::list([Value::Int(id)]));
        assert_eq!(contract(&db,id).await.unwrap().price,1001);
        assert_eq!(contract(&db,id).await.unwrap().collateral,2003);
        assert_eq!(capture.call(&mut bidder,"first-bid","contractProxy","PlaceBid",&[Value::Int(id),Value::Float(10.01),Value::Bool(true)],None).await.unwrap(),Value::Bool(true));
        // A real lower bid must refuse without recording money or a bid.
        assert!(place_bid(&rival,id,10.00,true).await.is_err());
        assert_eq!(wallet(&db,second.id,key).await,"1000000.00");
        assert_eq!(capture.call(&mut rival,"outbid","contractProxy","PlaceBid",&[Value::Int(id),Value::Float(10.02),Value::Bool(true)],None).await.unwrap(),Value::Bool(true));
        assert_eq!(wallet(&db,first.id,key).await,"1000000.00");
        assert_eq!(capture.call(&mut bidder,"buyout","contractProxy","PlaceBid",&[Value::Int(id),Value::Float(20.03),Value::Bool(true)],None).await.unwrap(),Value::Bool(true));
        assert!(place_bid(&rival,id,30.0,true).await.is_err());
        for (name,client) in [("seller-journal",&mut seller),("bidder-journal",&mut bidder),("rival-journal",&mut rival)] {
            capture.call(client,name,"account","GetTransactions",&[Value::Int(i64::from(key)),Value::None,Value::None,Value::Bool(true)],None).await.unwrap();
        }
        let row = db.query_one("SELECT status,acceptor_id,price::text AS price,collateral::text AS collateral,paid_deposit::text AS deposit FROM game.contracts WHERE contract_id=$1", &[&id]).await.unwrap();
        let bids = db.query("SELECT amount::text AS amount FROM game.contract_bids WHERE contract_id=$1 ORDER BY bid_id", &[&id]).await.unwrap().iter().map(|row|row.get::<_,String>("amount")).collect::<Vec<_>>();
        let journal = db.query("SELECT j.entry_type_id,j.amount::text AS amount,j.balance_after::text AS balance FROM game.wallet_journal j JOIN game.wallet_accounts a USING(account_id) WHERE j.reference_id=$1 AND a.owner_id=ANY($2) ORDER BY j.journal_id", &[&id,&vec![issuer.id,first.id,second.id]]).await.unwrap().iter().map(|row|json!([row.get::<_,i32>("entry_type_id"),row.get::<_,String>("amount"),row.get::<_,String>("balance")])).collect::<Vec<_>>();
        let item = db.query_one("SELECT owner_id,location_id FROM game.items WHERE item_id=$1", &[&root]).await.unwrap();
        capture.state("settled-cents",json!({"contract_id":id,"status":row.get::<_,i32>("status"),"acceptor":row.get::<_,i64>("acceptor_id"),
            "price":row.get::<_,String>("price"),"buyout":row.get::<_,String>("collateral"),"deposit":row.get::<_,String>("deposit"),"bids":bids,
            "seller":wallet(&db,issuer.id,key).await,"first":wallet(&db,first.id,key).await,"second":wallet(&db,second.id,key).await,
            "owner":item.get::<_,i64>("owner_id"),"location":item.get::<_,i64>("location_id"),"journal":journal}));
        capture.finish();
    }).await;
    f::cleanup(&db,issuer).await;
    f::cleanup(&db,first).await;
    f::cleanup(&db,second).await;
    result.unwrap();
}

#[tokio::test]
#[ignore = "requires a dedicated test database with SDE"]
async fn exchange_large_integer_price_and_half_cent_reward_remain_exact() {
    use crate::services::tests::fixture;
    crate::tests::init_config();
    let db = Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let issuer = fixture::create(&db).await.unwrap();
    let buyer = fixture::create(&db).await.unwrap();
    let task_db = db.clone();
    let result = tokio::spawn(async move {
        let db = task_db;
        let (mut seller, _p1) = crate::services::tests::client(db.clone(),issuer.character).await;
        let (mut purchaser, _p2) = crate::services::tests::client(db.clone(),buyer.character).await;
        let station = seller.sde.map.stations().find(|s| s.solar_system_id.is_some()).unwrap();
        let start = station.station_id;
        let system = station.solar_system_id.unwrap();
        for client in [&mut seller,&mut purchaser] {
            client.session.apply(vec![("stationid",Value::Int(start)),("solarsystemid2",Value::Int(system))]);
        }
        let item_type = seller.sde.types.iter().find(|t| t.type_id > 0 && t.category_id == Some(infinity_core::consts::CATEGORY_CHARGE) && t.published == Some(true)).unwrap().type_id;
        let root = transfers::insert(&db,item_type,issuer.character,start,FLAG_HANGAR,1).await.unwrap();
        db.execute("UPDATE game.characters SET balance=20000 WHERE character_id=$1", &[&issuer.character]).await.unwrap();
        db.execute("UPDATE game.characters SET balance=9007199254741001.45 WHERE character_id=$1", &[&buyer.character]).await.unwrap();
        let payload = Value::dict([
            ("contractType",Value::Int(i64::from(TYPE_ITEM_EXCHANGE))),("startStationID",Value::Int(start)),
            ("assignedToID",Value::Int(buyer.character)),("price",Value::Int(9_007_199_254_741_001)),
            ("reward",Value::Float(1.125)),("itemList",Value::list([Value::tuple([Value::Int(root),Value::Int(1)])])),
        ]);
        let kwargs = Value::Dict(vec![]);
        let result = crate::services::dispatch(&mut seller,&Call { request:None,service:"contractProxy",method:"CreateContract",args:&[payload],kwargs:&kwargs,bound:false,bind_params:None }).await.unwrap();
        let id = result.items().unwrap()[0].as_int().unwrap();
        let quote = contract(&db,id).await.unwrap();
        assert_eq!((quote.price,quote.reward),(900_719_925_474_100_100,113));
        assert!(accept(&purchaser,id,false).await.is_ok());
        let row = db.query_one("SELECT balance::text AS balance FROM game.characters WHERE character_id=$1", &[&buyer.character]).await.unwrap();
        assert_eq!(row.get::<_,String>("balance"),"1.58");
        let row = db.query_one("SELECT balance::text AS balance FROM game.characters WHERE character_id=$1", &[&issuer.character]).await.unwrap();
        assert_eq!(row.get::<_,String>("balance"),"9007199254750999.87");
        let owner = db.query_one("SELECT owner_id,location_id FROM game.items WHERE item_id=$1", &[&root]).await.unwrap();
        assert_eq!((owner.get::<_,i64>("owner_id"),owner.get::<_,i64>("location_id")),(buyer.character,start));
        let rows = db.query("SELECT j.entry_type_id,j.amount::text AS amount,j.balance_after::text AS balance FROM game.wallet_journal j JOIN game.wallet_accounts a USING(account_id) WHERE a.owner_id=$1 AND j.reference_id=$2 ORDER BY j.journal_id", &[&buyer.character,&id]).await.unwrap();
        assert_eq!(rows.iter().map(|r|(r.get::<_,i32>("entry_type_id"),r.get::<_,String>("amount"),r.get::<_,String>("balance"))).collect::<Vec<_>>(),
            vec![(71,"-9007199254741001.00".into(),"0.45".into()),(68,"1.13".into(),"1.58".into())]);
        assert!(accept(&purchaser,id,false).await.is_err());
        assert_eq!(db.query_one("SELECT count(*) AS n FROM game.wallet_journal j JOIN game.wallet_accounts a USING(account_id) WHERE a.owner_id=$1 AND j.reference_id=$2", &[&buyer.character,&id]).await.unwrap().get::<_,i64>("n"),2);
    }).await;
    db.execute("DELETE FROM game.contract_items WHERE contract_id IN (SELECT contract_id FROM game.contracts WHERE issuer_id=$1)", &[&issuer.character]).await.unwrap();
    db.execute("DELETE FROM game.contracts WHERE issuer_id=$1", &[&issuer.character]).await.unwrap();
    fixture::cleanup(&db,issuer).await.unwrap();
    fixture::cleanup(&db,buyer).await.unwrap();
    result.unwrap();
}
