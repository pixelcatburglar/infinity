//! One typed corporation-project request kernel behind the shared scoped content commit.
//! Authenticated gateway inputs are already decoded; all mutations delegate to canonical operations.
//! No default success, private-record existence probe or transport retry framework lives here.
use infinity_service::identity::Identity;
use infinity_storage::dao::projects::instances::Scope;
use crate::gateway::corporation_projects::model::{Request,Response};
use super::{Resources,Error,model,create,manual,rewards,queries,terminal};

pub(crate) async fn execute(resources:Resources,identity:Identity,user:i64,application:[u8;16],request:Request,at:i64)->Result<Response,Error>{
    if identity.char_id<=0||user<=0{return Err(Error::Forbidden)}
    match request{
        Request::Get(id)=>Ok(Response::Goal(queries::get(&resources,&identity,&model::id_text(&id)).await?)),
        Request::Capacity=>{let(count,capacity)=queries::capacity(&resources,&identity).await?;Ok(Response::Capacity{count,capacity})},
        Request::Create(draft)=>Ok(Response::Created(create::create(&resources,&identity,user,application,draft,at).await?)),
        Request::Close(id)=>{terminal::close(&resources,&identity,&model::id_text(&id),super::NAMESPACE,at).await?;Ok(Response::Empty)},
        Request::Delete(id)=>{terminal::delete(&resources,&identity,&model::id_text(&id),at).await?;Ok(Response::Empty)},
        Request::Manual{goal,current,new}=>{manual::set(&resources,&identity,&model::id_text(&goal),current,new,at).await?;Ok(Response::Empty)},
        Request::Active(page)=>{let(ids,next)=queries::page(&resources,&identity,&page,Scope::Active).await?;Ok(Response::Page{ids,next})},
        Request::Inactive{page,start,duration}=>{
            let end=model::interval_end(start,duration)?;
            let start_at=model::filetime(start)?;
            let(ids,next)=queries::page(&resources,&identity,&page,Scope::Inactive{start:start_at,end}).await?;Ok(Response::Page{ids,next})
        },
        Request::Mine(page)=>{let(ids,next)=queries::page(&resources,&identity,&page,Scope::Mine{character:identity.char_id}).await?;Ok(Response::Page{ids,next})},
        Request::MySummary(id)=>Ok(Response::Summary(queries::my_summary(&resources,&identity,&model::id_text(&id)).await?)),
        Request::Contributors{goal,page}=>{let(summaries,next)=queries::contributors(&resources,&identity,&model::id_text(&goal),&page).await?;Ok(Response::Contributors{summaries,next})},
        Request::Redeem(id)=>{rewards::redeem(&resources,&identity,&model::id_text(&id)).await?;Ok(Response::Empty)},
    }
}
