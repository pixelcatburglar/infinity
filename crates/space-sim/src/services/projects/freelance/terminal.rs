//! Freelance Close response selection around the shared proven terminal boundary.
//! Uses the same receipt drain, retained liability and refund engine as corporation
//! projects. This adapter changes only the client-specific refusal oneofs.
use infinity_service::identity::Identity;
use crate::gateway::freelance_projects::model::{Response,Refusal};
use super::{refused,NAMESPACE,super::{Resources,Error}};
pub(crate) async fn close(resources:&Resources,identity:&Identity,id:&str,at:i64)->Result<Response,Error>{
 match super::super::terminal::close(resources,identity,id,NAMESPACE,at).await{
  Ok(())=>Ok(Response::Empty),
  Err(Error::Forbidden)=>Ok(refused(Refusal::CannotManageProjects)),
  Err(Error::Invalid)=>Ok(refused(Refusal::InvalidProjectState)),
  Err(error)=>Err(error),
 }
}
