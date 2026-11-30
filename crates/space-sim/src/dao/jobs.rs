//! Server-owned database fixtures for the canonical durable scheduler DAO.
//! Production statements and rows live in `infinity_storage::dao::jobs`.

#[cfg(all(test, any(feature = "tests-economy", feature = "tests-skills", feature = "tests-slash", feature = "tests-storage")))]
pub(crate) mod tests;
