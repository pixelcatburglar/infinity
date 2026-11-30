//! Tube lifecycle regressions. Database scenarios stay ignored until a dedicated
//! test database is configured; they use the real service core, not a fake state.
pub(in crate::services) mod fixture;
mod lifecycle;
mod custody;
mod abilities;
mod terminal;
mod wire;
mod families;
