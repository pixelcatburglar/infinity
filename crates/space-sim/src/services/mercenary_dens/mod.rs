//! Personal mercenary den authority, evolution and bounded durable production.
//! Mirrors sovereignty/mercenaryden client owner requests and mercenaryDen space
//! components. Uses game.mercenary_dens and frozen tactical offers; real dungeon
//! death transactions settle activity rewards and workforce at one boundary.
pub(crate) mod model;
pub(crate) mod authority;
pub(crate) mod queries;
pub(crate) mod evolution;
pub(crate) mod production;
pub(crate) mod transitions;
pub(crate) mod deployment;
pub(crate) mod storage;
pub(crate) mod combat;
pub mod recovery;
pub(crate) mod deadlines;
pub(crate) mod components;
pub(crate) mod notices;
pub(crate) mod activities;
