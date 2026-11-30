//! Closed growth, organization and communication business over shared service contracts.
//! Mirrors the character, skill, mission, corporation, alliance, mail and social client services.
//! Durable state uses storage DAOs; financial mutations use the canonical economy owners.
//! Transport, live space coordination and Lua policy execution remain caller-owned adapters.

pub mod access_groups;
pub mod agency;
pub mod alliances;
pub mod bookmarks;
pub mod calendar;
pub mod character;
pub mod corps;
pub mod daily_goals;
pub mod lookup_svc;
pub mod mail;
pub mod missions;
pub mod npe;
pub mod orgs;
pub mod settings_sharing;
pub mod skill_plans;
pub mod skills;
pub mod standings;
pub mod subscriptions;
