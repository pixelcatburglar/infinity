//! Daily-goal assignment, retained views and public protocol projection.
//! Definitions come from retained authored Lua content and game daily-goal tables.
//! Progress and reward settlement are handled by separate operations.

pub(crate) mod activation;
pub(crate) mod admin;
pub(crate) mod assignment;
pub(crate) mod facts;
pub mod progress;
pub(crate) mod payments;
pub(crate) mod qualification;
pub(crate) mod queries;
pub(crate) mod redeem;
pub mod rollover;
pub(crate) mod wire;

use std::sync::Arc;
use crate::{db::Db, lua, space::World};
use infinity_social::daily_goals::{Error, GoalSnapshot, GoalView, HistoryPage, DAILY_GOALS_NAMESPACE};
use infinity_sde::Sde;


#[derive(Clone)]
pub struct Resources {
    pub(crate) db: Db,
    pub(crate) world: Arc<World>,
    pub(crate) sde: Arc<Sde>,
    pub(crate) policies: lua::RetainedPolicies,
}
impl Resources {
    pub(crate) fn from_world(world: &Arc<World>) -> Result<Self, Error> {
        if !lua::enabled() { return Err(Error::Unavailable); }
        Ok(Self { db: world.db().clone(), world: Arc::clone(world), sde: Arc::clone(world.sde()), policies: lua::retained_policies().map_err(Error::from)? })
    }
}
