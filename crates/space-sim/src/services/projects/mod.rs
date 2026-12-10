//! Shared funded corporation and freelance project operations and retained earned rights.
//! Mirrors goal/corporationgoal and freelance public APIs over one project/pool engine.
//! Authored matching remains in retained Lua; source admission and terminal closure
//! use the same proven boundary, with canonical office and station custody adapters.
pub(crate) mod model;
pub(crate) mod create;
pub(crate) mod manual;
pub(crate) mod rewards;
pub(crate) mod queries;
pub(crate) mod gateway;
pub(crate) mod notices;
pub(crate) mod terminal;
pub(crate) mod delivery;
pub(crate) mod departure;
pub(crate) mod freelance;

pub mod progress;
use std::sync::Arc;
use crate::{db::Db, lua, space::World};
use infinity_service::call::CallError;

pub(crate) const NAMESPACE: &str = "corporation_projects";
#[derive(Clone)]
pub(crate) struct Resources {
    pub(crate) db: Db, pub(crate) world: Arc<World>, pub(crate) sde: Arc<infinity_sde::Sde>,
    pub(crate) policies: lua::RetainedPolicies,
    pub(crate) config: infinity_config::game::projects::ProjectsConfig,
    pub(crate) request_policy: Option<lua::content::PinnedPolicy>,
}
impl Resources {
    pub(crate) fn from_world(world: &Arc<World>) -> Result<Self,Error> {
        Ok(Self { db: world.db().clone(), world: Arc::clone(world), sde: Arc::clone(world.sde()), policies: lua::retained_policies()?, config: infinity_config::game().projects.clone(), request_policy: None })
    }
}
#[derive(Debug)]
pub(crate) enum Error { Invalid, Forbidden, WalletAccessForbidden, NotFound, Conflict, Capacity, InsufficientFunds, Unavailable, Internal(CallError) }
impl From<infinity_storage::Error> for Error { fn from(error:infinity_storage::Error)->Self{Self::Internal(error.into())} }
impl From<anyhow::Error> for Error { fn from(error:anyhow::Error)->Self{Self::Internal(error.into())} }
impl From<CallError> for Error { fn from(error:CallError)->Self{ match error { CallError::User{..}=>Self::Forbidden,other=>Self::Internal(other) } } }
impl infinity_storage::transaction::TransactionError for Error {
    fn is_retryable_transaction(&self)->bool{match self{Self::Internal(error)=>infinity_storage::transaction::TransactionError::is_retryable_transaction(error),_=>false}}
}
impl From<Error> for CallError {
    fn from(error:Error)->Self{
        use infinity_core::messages::projects;
        let text=match error {
            Error::Internal(error)=>return error,
            Error::Invalid=>projects::INVALID,Error::Forbidden|Error::WalletAccessForbidden=>projects::FORBIDDEN,
            Error::NotFound=>projects::NOT_FOUND,Error::Conflict=>projects::CONFLICT,
            Error::Capacity=>projects::CAPACITY,Error::InsufficientFunds=>projects::INSUFFICIENT_FUNDS,
            Error::Unavailable=>projects::UNAVAILABLE,
        };
        infinity_service::call::notify_error(text)
    }
}
#[cfg(all(test, feature = "tests-social"))]
pub(crate) mod tests;
