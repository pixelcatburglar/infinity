//! Content owned by the retail capture: the published CDN payloads and cached
//! method calls, verified achievement and character-title catalogues, and UUID text encoding
//! shared by the gateway and static-data consumers.

pub mod achievements;
pub mod character_titles;
pub mod cdn;
pub mod retail;
pub mod uuid_text;

#[cfg(feature = "test-support")]
pub mod testing;
