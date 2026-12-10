//! Custodied upgrade installation items in game.items.
//! Source debits use the shared quantity plan; this module only creates the
//! resulting one-unit installed row or drops its retained real item into space.
use crate::{Executor,Error};
pub async fn install(ex:&(impl Executor+?Sized),hub:i64,owner:i64,type_id:i32,binding_owner:Option<i64>)->Result<i64,Error> {
    let row=ex.query_one("INSERT INTO game.items(type_id,owner_id,location_id,flag_id,quantity,singleton) VALUES($1,$2,$3,0,1,TRUE) RETURNING item_id",&[&type_id,&owner,&hub]).await?;
    let item = row.get("item_id");
    if let Some(bound) = binding_owner { super::soul_bound::bind(ex, item, bound).await?; }
    Ok(item)
}
pub async fn release(ex:&(impl Executor+?Sized),item:i64,hub:i64,root:i64)->Result<bool,Error> {
    Ok(ex.execute("UPDATE game.items SET location_id=$3,flag_id=0,x=NULL,y=NULL,z=NULL WHERE item_id=$1 AND location_id=$2 AND quantity=1 AND singleton",&[&item,&hub,&root]).await?==1)
}
/// Installed assets follow their physical Hub, including neutralization/claim.
pub async fn transfer_owner(ex:&(impl Executor+?Sized),hub:i64,from:i64,to:i64)->Result<bool,Error> {
    if !super::soul_bound::transfer_allowed(ex, &[hub], to).await? { return Ok(false); }
    let row=ex.query_one("WITH installed AS MATERIALIZED (SELECT installation_item_id FROM game.sov_hub_upgrades WHERE hub_id=$1), locked AS MATERIALIZED (SELECT i.item_id FROM game.items i JOIN installed u ON u.installation_item_id=i.item_id ORDER BY i.item_id FOR UPDATE OF i), moved AS (UPDATE game.items SET owner_id=$3 WHERE item_id IN (SELECT item_id FROM locked) AND location_id=$1 AND owner_id=$2 AND quantity=1 AND singleton AND flag_id=0 RETURNING item_id) SELECT (SELECT count(*) FROM moved)=(SELECT count(*) FROM installed) AS matched",&[&hub,&from,&to]).await?;
    Ok(row.get("matched"))
}
