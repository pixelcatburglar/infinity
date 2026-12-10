//! Shared skyhook resources and immutable query projections.
//! Rows live in game.skyhooks; resource facts come from retained Registry packages.
//! Space simulation, damage and protocol encoding live in their owning adapters.
use std::sync::Arc;
use crate::{db::Db,space::World,lua::content::sov_infrastructure::Definitions};
use infinity_sde::Sde;
use infinity_storage::dao::skyhooks::{SkyhookRow,StockRow};
#[derive(Clone)]
pub(crate) struct Resources { pub db:Db, pub sde:Arc<Sde>, pub world:Arc<World> }
#[derive(Clone)]
pub(crate) struct Projection { pub row:SkyhookRow, pub stocks:Vec<StockRow>, pub definitions:Arc<Definitions> }
