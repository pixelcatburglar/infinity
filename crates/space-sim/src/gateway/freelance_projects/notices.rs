//! Thirteen exact committed freelance notices, without recipient selection.
//! Mirrors freelance project and itemdelivery listeners; only authorized business
//! outcomes reach this codec. Reconnects recover snapshots, not private deltas.
use anyhow::Result;
use prost_reflect::{DynamicMessage,ReflectMessage,Value};
use super::{model::*,encode::*};
use crate::gateway::message::{child,named,nested,sequential,set};
pub(super) fn notice(n:&Notice)->Result<DynamicMessage>{
 let name=match n{Notice::Created{..}=>"Created",Notice::Completed(_)=>"Completed",Notice::Closed(_)=>"Closed",Notice::Expired(_)=>"Expired",Notice::Progressed{..}=>"Progressed",Notice::ParticipantContributed{..}=>"ParticipantContributed",Notice::ParticipantRewardRedeemed{..}=>"ParticipantRewardRedeemed",Notice::ParticipantKicked{..}=>"ParticipantKicked",Notice::ParticipantAdded{..}=>"ParticipantAdded",Notice::ParticipantRemoved{..}=>"ParticipantRemoved",Notice::AclDeleted{..}=>"AclDeleted",Notice::ContributionSucceeded{..}=>"ContributionSucceeded",Notice::ContributionFailed{..}=>"ContributionFailed"};
 let prefix=if matches!(n,Notice::ContributionSucceeded{..}|Notice::ContributionFailed{..}){"eve_public.freelance.contributionmethod.itemdelivery.api."}else{"eve_public.freelance.project.api."};
 let mut m=named(&format!("{prefix}{name}Notice"))?;
 match n{
 Notice::Created{project:p,admin}=>{uuid(&mut m,"project",&p.id)?;nested(&mut m,"attributes",project(p)?)?;let mut a=child(&m.descriptor(),"admin_project_details")?;access(&mut a,admin)?;nested(&mut m,"admin_project_details",a)?;},
 Notice::Completed(id)|Notice::Closed(id)|Notice::Expired(id)=>uuid(&mut m,"project",id)?,
 Notice::Progressed{project,total_project_progress,total_contributors}=>{uuid(&mut m,"project",project)?;set(&mut m,"total_project_progress",Value::U64(*total_project_progress))?;set(&mut m,"total_contributors",Value::U32(*total_contributors))?;},
 Notice::ParticipantContributed{project,participant,total_participant_progress}=>{uuid(&mut m,"project",project)?;sequential(&mut m,"participant",u64::try_from(*participant)?)?;set(&mut m,"total_participant_progress",Value::U64(*total_participant_progress))?;},
 Notice::ParticipantRewardRedeemed{project,participant}|Notice::ParticipantKicked{project,participant}=>{uuid(&mut m,"project",project)?;sequential(&mut m,"participant",u64::try_from(*participant)?)?;},
 Notice::ParticipantAdded{project,committed_participants,total_participants}=>{uuid(&mut m,"project",project)?;set(&mut m,"committed_participants",Value::U32(*committed_participants))?;set(&mut m,"total_participants",Value::U32(*total_participants))?;},
 Notice::ParticipantRemoved{project,committed_participants}=>{uuid(&mut m,"project",project)?;set(&mut m,"committed_participants",Value::U32(*committed_participants))?;},
 Notice::AclDeleted{project,acl}=>{uuid(&mut m,"project",project)?;sequential(&mut m,"acl",u64::try_from(*acl)?)?;},
 Notice::ContributionSucceeded{delivery,contributed,remainder}=>{uuid(&mut m,"delivery",delivery)?;set(&mut m,"contributed",Value::U64(*contributed))?;set(&mut m,"remainder",Value::U64(*remainder))?;},
 Notice::ContributionFailed{delivery}=>uuid(&mut m,"identifier",delivery)?,
 }Ok(m)
}
