//! Site loot roots are not ordinary cargo containers. Group membership only
//! identifies candidates; every endpoint batch revalidates durable opened-site
//! membership, and reachability separately requires a live visible actor root.
use std::collections::HashSet;
use infinity_service::call::{CallError,db_err};
use infinity_storage::Executor;
pub(super) fn group(group:i64)->bool {
    group==i64::from(infinity_core::consts::GROUP_SPAWN_CONTAINER)
        || group==i64::from(infinity_core::consts::GROUP_SPEW_CONTAINER)
}
pub(super) fn candidate(sde:&infinity_sde::Sde,type_id:i32)->bool {
    sde.types.get(type_id).and_then(|ty|ty.group_id).is_some_and(|id|group(i64::from(id)))
}
pub(super) async fn opened(ex:&(impl Executor+?Sized),ids:&[i64],system:Option<i64>)->Result<HashSet<i64>,CallError>{
    let Some(system)=system else{return Ok(HashSet::new())};
    Ok(infinity_storage::dao::exploration::site_containers::opened(ex,ids,system).await.map_err(db_err)?.into_iter().map(|row|row.item).collect())
}
