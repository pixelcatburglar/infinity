//! Immutable resources and committed owner projection for mercenary den requests.
//! Mirrors mercenaryden/data/mercenary_den.py; condition remains space authority.
use std::sync::Arc;
#[derive(Clone)]
pub(crate) struct Resources {pub db:crate::db::Db,pub sde:Arc<infinity_sde::Sde>,pub world:Arc<crate::space::World>}
#[derive(Clone)]
pub(crate) struct Projection {
    pub row:infinity_storage::dao::mercenary_dens::Row,
    pub definitions:Arc<crate::lua::content::mercenary_dens::Policy>,
    pub workforce_basis:i64,pub skyhook_owner:i64,pub cargo_extraction_enabled:bool,
}
