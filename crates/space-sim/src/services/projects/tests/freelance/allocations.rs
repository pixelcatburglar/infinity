//! Narrow delivery-linked allocation identities for strict item notices.
//! All predicates except newly allocated IDs are frozen from fixture inputs.
//! Queries never return expected quantities, owners or types to the oracle.
use super::*;

pub(super) const ESCROW_QUERY:&str="SELECT d.escrow_location AS value,d.delivery_id::text AS delivery_uuid,d.source_item_id,d.character_id,d.station_id,i.type_id,i.quantity,i.owner_id,i.flag_id,i.location_id FROM game.freelance_project_deliveries d JOIN game.items i ON i.item_id=d.escrow_item_id WHERE d.delivery_id=$1::text::uuid AND d.source_item_id=$2 AND d.character_id=$3 AND d.station_id=$4 AND i.type_id=$5 AND i.quantity=$6 AND i.owner_id=$7 AND i.flag_id=$8 AND d.station_id=$9 AND d.escrow_location>$10 AND d.escrow_location<=$11 AND d.status='escrowed' AND i.location_id=d.escrow_location ORDER BY d.delivery_id LIMIT 2";
pub(super) const ACCEPTED_QUERY:&str="SELECT i.item_id AS value,d.delivery_id::text AS delivery_uuid,d.source_item_id,d.character_id,d.station_id,i.type_id,i.quantity,i.owner_id,i.flag_id,i.location_id FROM game.freelance_project_deliveries d JOIN game.items i ON i.type_id=$5 AND i.quantity=$6 AND i.owner_id=$7 AND i.flag_id=$8 AND i.location_id=$9 WHERE d.delivery_id=$1::text::uuid AND d.source_item_id=$2 AND d.character_id=$3 AND d.station_id=$4 AND i.item_id>$10 AND i.item_id<=$11 AND d.status='succeeded' AND d.accepted=$6 AND d.escrow_location=$12 ORDER BY i.item_id LIMIT 2";

pub(super) fn selector(kind:&str,step:&str,delivery_symbol:&str,source:i64,actor:i64,station:i64,type_id:i32,quantity:i64,owner:i64,flag:i32,location:i64,min:i64,max:i64,escrow_symbol:Option<&str>)->Value{
    let mut value=json!({"kind":kind,"step":step,"delivery_symbol":delivery_symbol,"source_item_id":source,"character_id":actor,
        "station_id":station,"type_id":type_id,"quantity":quantity,"owner_id":owner,"flag_id":flag,"location_id":location,
        "min_id":min,"max_id":max,"query":if kind=="delivery_escrow_id"{ESCROW_QUERY}else{ACCEPTED_QUERY},"expected_count":1});
    if let Some(symbol)=escrow_symbol{value["escrow_symbol"]=json!(symbol);}value
}
pub(super) async fn resolve(scene:&Scene,capture:&mut Capture,symbol:&str,spec:&Value,delivery:&str,escrow:Option<i64>)->i64{
    let source=spec["source_item_id"].as_i64().unwrap();let actor=spec["character_id"].as_i64().unwrap();let station=spec["station_id"].as_i64().unwrap();
    let type_id=i32::try_from(spec["type_id"].as_i64().unwrap()).unwrap();let quantity=spec["quantity"].as_i64().unwrap();let owner=spec["owner_id"].as_i64().unwrap();
    let flag=i32::try_from(spec["flag_id"].as_i64().unwrap()).unwrap();let location=spec["location_id"].as_i64().unwrap();let min=spec["min_id"].as_i64().unwrap();let max=spec["max_id"].as_i64().unwrap();
    let mut params:Vec<&(dyn tokio_postgres::types::ToSql+Sync)>=vec![&delivery,&source,&actor,&station,&type_id,&quantity,&owner,&flag,&location,&min,&max];
    if let Some(escrow)=&escrow{params.push(escrow);}
    let rows=scene.db.query(spec["query"].as_str().unwrap(),&params).await.unwrap();assert_eq!(rows.len(),1,"frozen delivery allocation must have exactly one candidate");
    let row=&rows[0];let value:i64=row.get("value");assert!(value>min&&value<=max&&min>=1_000_000_000_000);
    let rows=vec![json!({"value":value,"delivery_uuid":row.get::<_,String>("delivery_uuid"),"source_item_id":row.get::<_,i64>("source_item_id"),
        "character_id":row.get::<_,i64>("character_id"),"station_id":row.get::<_,i64>("station_id"),"type_id":row.get::<_,i32>("type_id"),"quantity":row.get::<_,i64>("quantity"),
        "owner_id":row.get::<_,i64>("owner_id"),"flag_id":row.get::<_,i32>("flag_id"),"location_id":row.get::<_,i64>("location_id")})];
    capture.delivery_allocation(symbol,spec,value,delivery,rows);value
}
