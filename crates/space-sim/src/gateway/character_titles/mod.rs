//! Title catalogue, public equipped state, owned-title pages and GM receivers.
//! Mirrors the character title request messenger and notice listener. Uses
//! immutable CHTI content and durable ownership/equipment; achievements and
//! unconsumed bubble-wide title notices are outside this module.
pub(super) mod definition;
pub(super) mod api;
pub(super) mod admin;
pub(crate) mod wire;

fn error(error: crate::services::character_titles::Error) -> super::error::GatewayError {
    use crate::services::character_titles::Error;
    use super::error::{FailureCode, GatewayError};
    match error {
        Error::Forbidden | Error::NotOwned => GatewayError::refusal(FailureCode::Forbidden),
        Error::Missing => GatewayError::refusal(FailureCode::NotFound),
        Error::Database(error) => GatewayError::Database(error),
        Error::Internal(error) => GatewayError::Internal(error),
    }
}

#[cfg(all(test, feature = "tests-gateway"))] mod tests;
