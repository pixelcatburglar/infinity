//! Stack identity and nested assets through actual inventory/economy dispatch.
use super::*;

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with real SDE; target under four minutes"]
async fn stacks_and_nested_transfers_do_not_launder_bindings() {
    let mut f = Station::new().await;
    let owner = f.actor.character;
    let other = fixture::create(&f.db).await.unwrap();
    f.db.execute("UPDATE game.characters SET station_id=$2,balance=1000000000 WHERE character_id=$1", &[&other.character,&f.station]).await.unwrap();
    let ty = f.client.sde.types.iter().find(|t| t.category_id == Some(infinity_core::consts::CATEGORY_CHARGE) && t.published == Some(true) && t.market_group_id.is_some() && f.client.sde.is_tradable(t.type_id)).unwrap().type_id;
    let bound = f.stack(ty,10).await;
    let ordinary = f.stack(ty,7).await;
    let plain = Value::Dict(vec![]);
    let hangar = f.hangar();
    bind(&mut f.client,bound).await;
    let split = rpc(&mut f.client,"invbroker","SplitStack",&[Value::Int(f.station),Value::Int(bound),Value::Int(3),Value::Int(owner)],&plain,Some(&Value::tuple([Value::Int(f.station),Value::Int(infinity_core::consts::GROUP_STATION)]))).await.unwrap().as_int().unwrap();
    assert_eq!((quantity(&f.db,bound).await,quantity(&f.db,split).await),(7,3));
    assert_eq!(binding(&f.db,split).await,Some(owner));
    refused(rpc(&mut f.client,"invInventory","MultiMerge",&[Value::list([Value::tuple([Value::Int(split),Value::Int(ordinary),Value::Int(3)])]),Value::Int(f.station)],&plain,Some(&hangar)).await);
    assert_eq!(quantity(&f.db,ordinary).await,7);
    assert_eq!(quantity(&f.db,split).await,3);
    assert_eq!(rpc(&mut f.client,"invInventory","MultiMerge",&[Value::list([Value::tuple([Value::Int(split),Value::Int(bound),Value::Int(3)])]),Value::Int(f.station)],&plain,Some(&hangar)).await.unwrap(),Value::None);
    assert_eq!(quantity(&f.db,bound).await,10);
    assert_eq!(quantity(&f.db,split).await,0);
    let second_bound = f.stack(ty,2).await;
    bind(&mut f.client,second_bound).await;
    rpc(&mut f.client,"invInventory","StackAll",&[],&plain,Some(&hangar)).await.unwrap();
    let stacks = f.db.query("SELECT i.item_id,i.quantity,b.bound_owner_id FROM game.items i LEFT JOIN game.item_soul_bindings b USING(item_id) WHERE owner_id=$1 AND type_id=$2 ORDER BY i.item_id", &[&owner,&ty]).await.unwrap();
    assert_eq!(stacks.len(),2);
    assert_eq!(stacks.iter().filter(|r| r.get::<_,Option<i64>>("bound_owner_id")==Some(owner)).map(|r| r.get::<_,i64>("quantity")).sum::<i64>(),12);
    assert_eq!(stacks.iter().filter(|r| r.get::<_,Option<i64>>("bound_owner_id").is_none()).map(|r| r.get::<_,i64>("quantity")).sum::<i64>(),7);
    let bound = stacks.iter().find(|r| r.get::<_,Option<i64>>("bound_owner_id")==Some(owner)).unwrap().get::<_,i64>("item_id");
    let box_type = f.client.sde.types.iter().find(|t| t.group_id.is_some_and(|g| infinity_core::consts::CARGO_CONTAINER_GROUPS.contains(&g)) && t.published==Some(true) && f.client.sde.is_tradable(t.type_id)).unwrap().type_id;
    let root = f.stack(box_type,1).await;
    rpc(&mut f.client,"invbroker","AssembleCargoContainer",&[Value::Int(root),Value::None,Value::Float(0.0)],&plain,Some(&Value::tuple([Value::Int(f.station),Value::Int(infinity_core::consts::GROUP_STATION)]))).await.unwrap();
    let root_params = Value::tuple([Value::Int(root)]);
    let moving = Value::dict([("flag",Value::Int(i64::from(infinity_core::consts::FLAG_CARGO))), ("qty",Value::Int(1))]);
    let leaf = rpc(&mut f.client,"invInventory","Add",&[Value::Int(bound),Value::Int(f.station)],&moving,Some(&root_params)).await.unwrap().as_int().unwrap();
    assert_eq!(binding(&f.db,leaf).await,Some(owner));
    assert_eq!(quantity(&f.db,bound).await,11);
    let (tx,mut rx) = tokio::sync::mpsc::unbounded_channel();
    let (tx2,mut rx2) = tokio::sync::mpsc::unbounded_channel();
    f.client.world.register_pilot(owner,tx);
    f.client.world.register_pilot(other.character,tx2);
    rpc(&mut f.client,"trademgr","InitiateTrade",&[Value::Int(other.character)],&plain,None).await.unwrap();
    let trade = infinity_storage::dao::trades::open_for(&f.db,owner).await.unwrap().unwrap();
    let trade_params = Value::Int(trade.id);
    while rx.try_recv().is_ok() {} while rx2.try_recv().is_ok() {}
    refused(rpc(&mut f.client,"trademgr","MultiAdd",&[Value::list([Value::Int(root)]),Value::Int(f.station)],&plain,Some(&trade_params)).await);
    assert!(infinity_storage::dao::trades::items(&f.db,trade.id).await.unwrap().is_empty());
    assert!(rx.try_recv().is_err() && rx2.try_recv().is_err());
    rpc(&mut f.client,"trademgr","Abort",&[],&plain,Some(&trade_params)).await.unwrap();
    let contract = Value::dict([("contractType",Value::Int(i64::from(infinity_economy::contracts::TYPE_ITEM_EXCHANGE))), ("startStationID",Value::Int(f.station)), ("itemList",Value::list([Value::tuple([Value::Int(root),Value::Int(1)])]))]);
    let before = f.db.query_one("SELECT count(*) AS n FROM game.contracts WHERE issuer_id=$1",&[&owner]).await.unwrap().get::<_,i64>("n");
    refused(rpc(&mut f.client,"contractProxy","CreateContract",&[contract.clone()],&plain,None).await);
    assert_eq!(f.db.query_one("SELECT count(*) AS n FROM game.contracts WHERE issuer_id=$1",&[&owner]).await.unwrap().get::<_,i64>("n"),before);
    let sale = infinity_service::values::keyval([("stationID",Value::Int(f.station)),("typeID",Value::Int(i64::from(ty))),("itemID",Value::Int(bound)),("price",Value::Float(1.0)),("quantity",Value::Int(11)),("officeID",Value::None)]);
    // A single-row batch propagates the actual gameplay refusal.
    refused(rpc(&mut f.client,"marketProxy","PlaceMultiSellOrder",&[Value::list([sale]),Value::Bool(false),Value::Int(1),Value::None],&plain,None).await);
    assert_eq!(binding(&f.db,bound).await,Some(owner));
    assert_eq!(binding(&f.db,leaf).await,Some(owner));
    assert_eq!(f.db.query_one("SELECT location_id FROM game.items WHERE item_id=$1",&[&root]).await.unwrap().get::<_,i64>("location_id"),f.station);
    let (mut issuer,_issuer_peer)=crate::services::tests::client(f.db.clone(),other.character).await;
    issuer.session.apply(vec![("stationid",Value::Int(f.station))]);
    let requested=Value::dict([("contractType",Value::Int(i64::from(infinity_economy::contracts::TYPE_ITEM_EXCHANGE))),("startStationID",Value::Int(f.station)),("requestItemTypeList",Value::list([Value::tuple([Value::Int(i64::from(ty)),Value::Int(18)])]))]);
    let request_id=rpc(&mut issuer,"contractProxy","CreateContract",&[requested],&plain,None).await.unwrap().items().unwrap()[0].as_int().unwrap();
    refused(rpc(&mut f.client,"contractProxy","AcceptContract",&[Value::Int(request_id),Value::Bool(false)],&plain,None).await);
    assert_eq!((quantity(&f.db,bound).await,quantity(&f.db,ordinary).await),(11,7));
    let leaf = rpc(&mut f.client,"invInventory","Add",&[Value::Int(leaf),Value::Int(root)],&Value::dict([("flag",Value::Int(i64::from(FLAG_HANGAR)))]),Some(&hangar)).await.unwrap().as_int().unwrap();
    assert_eq!(rpc(&mut f.client,"invInventory","QAUnBound",&[Value::Int(leaf)],&plain,Some(&hangar)).await.unwrap(),Value::None);
    rpc(&mut f.client,"invInventory","Add",&[Value::Int(leaf),Value::Int(f.station)],&Value::dict([("flag",Value::Int(i64::from(infinity_core::consts::FLAG_CARGO))),("qty",Value::Int(1))]),Some(&root_params)).await.unwrap();
    // The identical nested asset is tradable once the instance binding is gone.
    rpc(&mut f.client,"trademgr","InitiateTrade",&[Value::Int(other.character)],&plain,None).await.unwrap();
    let second = infinity_storage::dao::trades::open_for(&f.db,owner).await.unwrap().unwrap();
    let params = Value::Int(second.id);
    rpc(&mut f.client,"trademgr","MultiAdd",&[Value::list([Value::Int(root)]),Value::Int(f.station)],&plain,Some(&params)).await.unwrap();
    assert!(!infinity_storage::dao::trades::items(&f.db,second.id).await.unwrap().is_empty());
    rpc(&mut f.client,"trademgr","Abort",&[],&plain,Some(&params)).await.unwrap();
    let id = rpc(&mut f.client,"contractProxy","CreateContract",&[contract],&plain,None).await.unwrap().items().unwrap()[0].as_int().unwrap();
    rpc(&mut f.client,"contractProxy","DeleteContract",&[Value::Int(id)],&plain,None).await.unwrap();
    rpc(&mut f.client,"invInventory","QAUnBound",&[Value::Int(bound)],&plain,Some(&hangar)).await.unwrap();
    rpc(&mut f.client,"contractProxy","AcceptContract",&[Value::Int(request_id),Value::Bool(false)],&plain,None).await.unwrap();
    assert_eq!(f.db.query_one("SELECT COALESCE(sum(quantity),0)::bigint AS n FROM game.items WHERE owner_id=$1 AND type_id=$2",&[&other.character,&ty]).await.unwrap().get::<_,i64>("n"),18);
    // inventoryrestrictions/common/checks.py keeps type-list 142 permanent;
    // removing a runtime binding must not make such a type tradable.
    const SOULBOUND_TYPE_LIST:i64=142;
    let permanent_type=f.client.sde.types.iter().find(|t| t.published==Some(true) && f.client.sde.typelists.contains(SOULBOUND_TYPE_LIST,t.type_id,t.group_id,t.category_id)).unwrap().type_id;
    let permanent=f.stack(permanent_type,1).await;
    bind(&mut f.client,permanent).await;
    rpc(&mut f.client,"invInventory","QAUnBound",&[Value::Int(permanent)],&plain,Some(&hangar)).await.unwrap();
    assert_eq!(binding(&f.db,permanent).await,None);
    rpc(&mut f.client,"trademgr","InitiateTrade",&[Value::Int(other.character)],&plain,None).await.unwrap();
    let trade=infinity_storage::dao::trades::open_for(&f.db,owner).await.unwrap().unwrap();
    let params=Value::Int(trade.id);
    refused(rpc(&mut f.client,"trademgr","MultiAdd",&[Value::list([Value::Int(permanent)]),Value::Int(f.station)],&plain,Some(&params)).await);
    assert_eq!(quantity(&f.db,permanent).await,1);
    rpc(&mut f.client,"trademgr","Abort",&[],&plain,Some(&params)).await.unwrap();
    f.client.world.unobserve(other.character);
    let owners=vec![owner,other.character];
    f.db.execute("DELETE FROM game.trade_items WHERE trade_id IN (SELECT trade_id FROM game.trades WHERE char_a=ANY($1) OR char_b=ANY($1))",&[&owners]).await.unwrap();
    f.db.execute("DELETE FROM game.trades WHERE char_a=ANY($1) OR char_b=ANY($1)",&[&owners]).await.unwrap();
    f.db.execute("DELETE FROM game.contract_bids WHERE contract_id IN (SELECT contract_id FROM game.contracts WHERE issuer_id=ANY($1) OR acceptor_id=ANY($1))",&[&owners]).await.unwrap();
    f.db.execute("DELETE FROM game.contract_items WHERE contract_id IN (SELECT contract_id FROM game.contracts WHERE issuer_id=ANY($1) OR acceptor_id=ANY($1))",&[&owners]).await.unwrap();
    f.db.execute("DELETE FROM game.contracts WHERE issuer_id=ANY($1) OR acceptor_id=ANY($1)",&[&owners]).await.unwrap();
    fixture::cleanup(&f.db,other).await.unwrap();
    super::custody::roundtrips(&f.db,&f.client.sde).await;
    f.cleanup().await;
}
