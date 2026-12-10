//! Dependency-neutral service inputs, projections and transactional effect capabilities.
//! Runtime transport, actors, publication and the managed transaction runner remain caller-owned.
pub mod call;
pub mod identity;
pub mod values;
pub mod outbox;
pub mod item_volume;
pub mod sql_pattern;
pub mod corporation;
pub mod skills;
pub mod facts;
pub mod notifications;
pub mod items;
pub mod security;
pub mod inventory;
pub mod standings;
pub mod subscriptions;
pub mod soul_bound;
pub mod killmails;
