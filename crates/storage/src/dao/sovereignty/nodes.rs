//! Real item-backed command nodes. Capture anchors are separate from Hub structures.
//! Only active nodes exist here; completed identities are never reused.
use crate::Executor;
#[derive(Clone, Debug, PartialEq)]
pub struct NodeRow {
    pub item_id:i64, pub campaign_id:i64, pub system_id:i64, pub spawn_ordinal:i64,
    pub type_id:i32, pub x:f64, pub y:f64, pub z:f64,
}
const COLS:&str="n.item_id,n.campaign_id,n.system_id,n.spawn_ordinal,i.type_id,i.x,i.y,i.z";
impl NodeRow {
    fn from_row(r:&tokio_postgres::Row)->Self { Self {item_id:r.get("item_id"),campaign_id:r.get("campaign_id"),system_id:r.get("system_id"),spawn_ordinal:r.get("spawn_ordinal"),type_id:r.get("type_id"),x:r.get("x"),y:r.get("y"),z:r.get("z")} }
}
pub async fn read(ex:&(impl Executor+?Sized),item:i64)->Result<Option<NodeRow>,crate::Error> {
    Ok(ex.query_opt(&format!("SELECT {COLS} FROM game.sov_command_nodes n JOIN game.items i ON i.item_id=n.item_id WHERE n.item_id=$1"),&[&item]).await?.map(|r|NodeRow::from_row(&r)))
}
pub async fn list(ex:&(impl Executor+?Sized),campaign:Option<i64>,system:Option<i64>)->Result<Vec<NodeRow>,crate::Error> {
    Ok(ex.query(&format!("SELECT {COLS} FROM game.sov_command_nodes n JOIN game.items i ON i.item_id=n.item_id WHERE ($1::bigint IS NULL OR n.campaign_id=$1) AND ($2::bigint IS NULL OR n.system_id=$2) ORDER BY n.item_id"),&[&campaign,&system]).await?.iter().map(NodeRow::from_row).collect())
}
/// Caller holds campaign before allocating the physical item and capture anchor.
pub async fn create(ex:&(impl Executor+?Sized),campaign:i64,system:i64,ordinal:i64,type_id:i32,owner:i64,position:[f64;3])->Result<NodeRow,crate::Error> {
    let item:i64=ex.query_one("INSERT INTO game.items (type_id,owner_id,location_id,flag_id,quantity,singleton,x,y,z) VALUES ($1,$2,$3,0,1,TRUE,$4,$5,$6) RETURNING item_id",&[&type_id,&owner,&system,&position[0],&position[1],&position[2]]).await?.get("item_id");
    ex.execute("INSERT INTO game.sov_command_nodes (item_id,campaign_id,system_id,spawn_ordinal) VALUES ($1,$2,$3,$4)",&[&item,&campaign,&system,&ordinal]).await?;
    Ok(NodeRow {item_id:item,campaign_id:campaign,system_id:system,spawn_ordinal:ordinal,type_id,x:position[0],y:position[1],z:position[2]})
}
/// Delete the anchor first, then the node and its item, including unloaded systems.
pub async fn remove(ex:&(impl Executor+?Sized),node:&NodeRow)->Result<bool,crate::Error> {
    super::capture::remove(ex,node.item_id).await?;
    if ex.execute("DELETE FROM game.sov_command_nodes WHERE item_id=$1 AND campaign_id=$2",&[&node.item_id,&node.campaign_id]).await?!=1 {return Ok(false);}
    Ok(ex.execute("DELETE FROM game.items WHERE item_id=$1 AND location_id=$2 AND type_id=$3",&[&node.item_id,&node.system_id,&node.type_id]).await?==1)
}
pub async fn in_system(ex:&(impl Executor+?Sized),system:i64)->Result<Vec<NodeRow>,crate::Error> {
    list(ex,None,Some(system)).await
}
pub async fn lock(ex:&(impl Executor+?Sized),item:i64)->Result<Option<NodeRow>,crate::Error> {
    Ok(ex.query_opt(&format!("SELECT {COLS} FROM game.sov_command_nodes n JOIN game.items i ON i.item_id=n.item_id WHERE n.item_id=$1 FOR UPDATE OF n"),&[&item]).await?.map(|r|NodeRow::from_row(&r)))
}
