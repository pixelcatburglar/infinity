//! Authenticated personal mercenaryDen component calls and extraction display.
//! Mirrors ExtractInfomorphsToShip(flag, quantity). Real shield condition is
//! read from the resident actor, or the ordinary cold fitted-condition loader.
use infinity_service::{call::{CallResult,CallError},identity::Identity};
use infinity_storage::dao::mercenary_dens::Row;
use crate::client::Client;
use super::{model::Resources,authority::refused};
use marshal::Value;

pub(crate) async fn extraction_enabled(resources:&Resources,row:&Row)->Result<bool,CallError> {
    if row.activation_at>infinity_core::time::filetime_now()||row.reinforced_until.is_some() {return Ok(false);}
    let item=row.item_id;
    let condition=if let Some(condition)=resources.world.with(row.system_id,move |s|s.combat_condition_snapshot(item).and_then(|snapshot|snapshot.single().cloned())).await {
        condition
    } else {
        let fit=crate::services::fit::Fit::for_space_type(resources.sde.clone(),row.type_id,Vec::new());
        Some(crate::services::combat::prepare_condition_with_fit(&resources.db,item,&fit.dogma).await?.into_condition())
    };
    Ok(condition.is_some_and(|condition|condition.stats.max[0]>0.0&&condition.now[0]/condition.stats.max[0]>crate::space::mercenary_dens::EXTRACTION_SHIELD_THRESHOLD))
}
pub(crate) async fn call(c:&mut Client,item:i64,component:&str,method:&str,args:&[Value])->CallResult {
    let resources=Resources{db:c.db.clone(),sde:c.sde.clone(),world:c.world.clone()};
    match (component,method,args) {
        ("mercenaryDen","ExtractInfomorphsToShip",[Value::Int(flag),Value::Int(quantity)])=> {
            let flag=i32::try_from(*flag).map_err(|_|refused())?;
            super::storage::extract(resources,Identity::from_session(&c.session),item,flag,*quantity).await.map(Value::Int)
        }
        _=>Err(refused()),
    }
}
