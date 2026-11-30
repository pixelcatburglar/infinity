//! Runtime registration and durable scheduler adapters for skill-plan reconciliation.
//! Closed plan business and validation live in `infinity_social::skill_plans`.
//! Progress transport and job ownership remain with the server.
pub mod progress;
pub(crate) mod recovery;
#[cfg(all(test, feature = "tests-skills"))] mod tests;
#[cfg(all(test, feature = "tests-skills"))]
#[path = "corporation/tests.rs"] mod corporation_tests;
#[cfg(all(test, feature = "tests-skills"))]
#[path = "publication/tests.rs"] mod publication_tests;
#[cfg(all(test, feature = "tests-skills"))]
#[path = "validation/tests.rs"] mod validation_tests;
