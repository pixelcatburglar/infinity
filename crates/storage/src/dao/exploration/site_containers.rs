//! Current physical site-container membership and completed hack authority.
//! Uses existing exploration site/item rows; callers supply the current system
//! and separately validate live actor visibility and surface distance.
use crate::{Executor,Error};
use tokio_postgres::Row;
pub struct Container {pub item:i64}
impl Container {fn from_row(row:&Row)->Self{Self{item:row.get("item_id")}}}
pub async fn opened(ex:&(impl Executor+?Sized),ids:&[i64],system:i64)->Result<Vec<Container>,Error>{
    if ids.is_empty(){return Ok(Vec::new());}
    Ok(ex.query("SELECT DISTINCT i.item_id AS item_id FROM game.items i JOIN game.exploration_sites s ON i.item_id=ANY(s.containers) AND i.item_id=ANY(s.hacked) WHERE i.item_id=ANY($1) AND s.system_id=$2 AND s.in_space AND i.location_id=$2 AND i.flag_id=0 AND i.singleton AND i.quantity=1 AND i.jump_clone_id IS NULL ORDER BY i.item_id",&[&ids,&system]).await?.iter().map(Container::from_row).collect())
}
