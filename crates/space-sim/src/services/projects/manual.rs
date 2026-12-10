//! Manager-only Manual project compare-and-set progress.
//! Uses the actual actor, full u64 counters and the shared contribution/right allocator.
//! Lua policy is pinned outside locks; no wallet transfer occurs in this operation.
use infinity_service::identity::Identity;
use infinity_storage::dao::{corporations::registry,projects};
use crate::{db::outbox::{self,Outbox},lua::content::corporation_projects::model::{Method,Limit}};
use super::{Error,Resources,model,rewards,queries};

pub(crate) async fn set(resources:&Resources,identity:&Identity,id:&str,current:u64,new:u64,at:i64)->Result<(),Error>{
    if new<current{return Err(Error::Invalid)}
    let snapshot=queries::authorized(resources,identity,id).await?;
    let draft=model::draft(&snapshot)?;
    if draft.configuration.method!=Method::Manual{return Err(Error::Forbidden)}
    if new>snapshot.target{return Err(Error::Invalid)}
    let policy=resources.policies.resolve(&snapshot.namespace,&snapshot.version)?;
    let plan=crate::lua::content::corporation_projects::policy::prepare_existing(&policy,&draft)?;
    if !plan.valid{return Err(Error::Invalid)}
    if !plan.enabled{return Err(Error::Unavailable)}
    if plan.per_action_cap.is_some_and(|cap|new-current>cap){return Err(Error::Forbidden)}
    let ids=vec![snapshot.id.clone()];let actor=identity.char_id;
    resources.db.transaction::<_,_,Error,Outbox,_,_,_>(|tx,outbox|{
        let ids=ids.clone();let snapshot=snapshot.clone();let participation=draft.participation.clone();
        Box::pin(async move{
            infinity_storage::dao::lua_content::activations::lock_namespace(tx,super::NAMESPACE,false).await?;
            projects::admission::source(tx,&[snapshot.corporation_id],&[actor]).await?;
            if !registry::lock_admission(tx,&[],&[snapshot.corporation_id],&[actor]).await?{return Err(Error::Conflict)}
            model::manager(tx,actor,snapshot.corporation_id).await?;
            let rows=projects::instances::lock_sorted(tx,&ids).await?;let row=rows.first().ok_or(Error::NotFound)?;
            if row.revision!=snapshot.revision||row.progress!=current||row.status!="active"||row.deadline.is_some_and(|deadline|at>=deadline){return Err(Error::Conflict)}
            let participant=projects::participants::get(tx,&row.id,actor).await?;
            if let Some(Limit::Limited(limit))=participation{
                let previous=participant.as_ref().map_or(0,|p|p.progress);
                if previous.checked_add(new-current).is_none_or(|total|total>limit){return Err(Error::Forbidden)}
            }
            let remainder=participant.map(|p|p.remainder).unwrap_or_default();
            rewards::accept_in(tx,outbox,row,actor,new,&remainder,&format!("manual:{}:{}",row.id,row.revision),at).await?;
            Ok(())
        })
    },|(),outbox|std::future::ready({crate::scheduler::wake();outbox::dispatch_world((),outbox,&resources.world).map_err(Error::from)})).await
}
