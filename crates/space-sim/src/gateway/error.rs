//! Typed gateway failures for requestBroker.py response handling.
//! Uses DAO errors and server diagnostics; it does not expose diagnostics to clients.
//! Authentication and gameplay validation are handled by request consumers.

#[derive(Debug, Clone, Copy)]
pub(crate) enum FailureCode { NotModified, BadRequest, Unauthorized, Forbidden, NotFound, Conflict, Gone, PreconditionFailed, NotImplemented, Internal }
impl FailureCode {
    pub(super) fn status(&self) -> u32 {
        let status = match self {
            Self::NotModified => http::StatusCode::NOT_MODIFIED,
            Self::BadRequest => http::StatusCode::BAD_REQUEST,
            Self::Unauthorized => http::StatusCode::UNAUTHORIZED,
            Self::Forbidden => http::StatusCode::FORBIDDEN,
            Self::NotFound => http::StatusCode::NOT_FOUND,
            Self::Conflict => http::StatusCode::CONFLICT,
            Self::Gone => http::StatusCode::GONE,
            Self::PreconditionFailed => http::StatusCode::PRECONDITION_FAILED,
            Self::NotImplemented => http::StatusCode::NOT_IMPLEMENTED,
            Self::Internal => http::StatusCode::INTERNAL_SERVER_ERROR,
        };
        u32::from(status.as_u16())
    }
    /// Exact ASCII status token for `status_message`; requestBroker.py logs it
    /// as a byte string, so these stay machine-style, never localised.
    pub(super) fn status_text(&self) -> &'static str {
        match self {
            Self::NotModified => "NOT_MODIFIED",
            Self::BadRequest => "BAD_REQUEST",
            Self::Unauthorized => "UNAUTHORIZED",
            Self::Forbidden => "FORBIDDEN",
            Self::NotFound => "NOT_FOUND",
            Self::Conflict => "CONFLICT",
            Self::Gone => "GONE",
            Self::PreconditionFailed => "PRECONDITION_FAILED",
            Self::NotImplemented => "NOT_IMPLEMENTED",
            Self::Internal => "INTERNAL_ERROR",
        }
    }
}
#[derive(Debug)]
pub(crate) enum GatewayError {
    Refused { code: FailureCode, message: &'static str },
    Response { code: FailureCode, message: &'static str, payload: prost_reflect::DynamicMessage },
    Database(infinity_storage::Error),
    Internal(anyhow::Error),
}

impl From<infinity_storage::Error> for GatewayError {
    fn from(error: infinity_storage::Error) -> Self { Self::Database(error) }
}

impl GatewayError {
    pub(super) fn refusal(code: FailureCode) -> Self {
        Self::Refused { code, message: code.status_text() }
    }
}
