//! Only gateway failures are rendered here. Upstream HTTP replies retain
//! their own status, headers and body.
use axum::{
    Json,
    http::{HeaderValue, StatusCode as Status, header},
    response::{IntoResponse, Response},
};
use gpmux::{Error, StateError, channel, engine::accounting, protocol::Dialect, resource};
use serde_json::json;
use std::borrow::Cow;

pub(super) struct Failure {
    status: Status,
    code: &'static str,
    message: Cow<'static, str>,
}

impl Failure {
    fn new(status: Status, code: &'static str, message: impl Into<Cow<'static, str>>) -> Self {
        Self {
            status,
            code,
            message: message.into(),
        }
    }

    pub fn bad(message: &'static str) -> Self {
        Self::new(Status::BAD_REQUEST, "invalid_request", message)
    }

    pub fn unauthenticated() -> Self {
        Self::new(
            Status::UNAUTHORIZED,
            "invalid_api_key",
            "missing or invalid gateway credential",
        )
    }

    pub fn large() -> Self {
        Self::new(
            Status::PAYLOAD_TOO_LARGE,
            "request_too_large",
            "request body exceeds the document limit",
        )
    }

    pub fn upload() -> Self {
        Self::new(
            Status::PAYLOAD_TOO_LARGE,
            "request_too_large",
            "file exceeds the upload limit",
        )
    }

    pub fn timeout() -> Self {
        Self::new(
            Status::REQUEST_TIMEOUT,
            "request_timeout",
            "request body timed out",
        )
    }

    pub fn response(self, dialect: Dialect) -> Response {
        let Self {
            status,
            code,
            message,
        } = self;
        let (kind, google) = match status {
            Status::UNAUTHORIZED => ("authentication_error", "UNAUTHENTICATED"),
            Status::FORBIDDEN => ("permission_error", "PERMISSION_DENIED"),
            Status::NOT_FOUND => ("not_found_error", "NOT_FOUND"),
            Status::TOO_MANY_REQUESTS => ("rate_limit_error", "RESOURCE_EXHAUSTED"),
            Status::PAYLOAD_TOO_LARGE => ("request_too_large", "RESOURCE_EXHAUSTED"),
            Status::REQUEST_TIMEOUT => ("invalid_request_error", "DEADLINE_EXCEEDED"),
            Status::CONFLICT => ("invalid_request_error", "ABORTED"),
            Status::SERVICE_UNAVAILABLE => ("overloaded_error", "UNAVAILABLE"),
            status if status.is_server_error() => ("api_error", "INTERNAL"),
            _ => ("invalid_request_error", "INVALID_ARGUMENT"),
        };
        let body = match dialect {
            Dialect::Claude => json!({"type":"error","error":{"type":kind,"message":message}}),
            Dialect::Gemini => {
                json!({"error":{"code":status.as_u16(),"status":google,"message":message}})
            }
            _ => json!({"error":{"type":kind,"code":code,"message":message}}),
        };
        let mut response = (status, Json(body)).into_response();
        if status == Status::UNAUTHORIZED {
            let headers = response.headers_mut();
            headers.insert(header::WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"));
        }
        response
    }
}

impl From<Error> for Failure {
    fn from(error: Error) -> Self {
        use resource::Error as Resource;
        let (status, code) = match &error {
            Error::InvalidRequest { field, reason } => {
                return Self::new(
                    Status::BAD_REQUEST,
                    "invalid_request",
                    format!("{field}: {reason}"),
                );
            }
            Error::Conversion(detail) => {
                return Self::new(Status::BAD_REQUEST, "conversion_error", detail.to_string());
            }
            Error::State(StateError::Missing | StateError::Expired) => {
                (Status::BAD_REQUEST, "previous_response_not_found")
            }
            Error::State(StateError::Conflict) | Error::Resource(Resource::AlreadyExists) => {
                (Status::CONFLICT, "conflict")
            }
            Error::Resource(Resource::NotFound | Resource::Expired) => {
                (Status::NOT_FOUND, "not_found")
            }
            Error::Unauthenticated => return Self::unauthenticated(),
            Error::Resource(Resource::TooLarge) => return Self::large(),
            Error::Resource(Resource::Unsupported | Resource::LengthMismatch)
            | Error::ClientTransport(_) => (Status::BAD_REQUEST, "invalid_request"),
            Error::Forbidden | Error::Accounting(accounting::Error::Forbidden) => {
                (Status::FORBIDDEN, "access_denied")
            }
            Error::Limit
            | Error::Upstream(channel::Failure::Rejected(Status::TOO_MANY_REQUESTS)) => {
                (Status::TOO_MANY_REQUESTS, "rate_limit_exceeded")
            }
            Error::Reply(_) | Error::Upstream(_) => (Status::BAD_GATEWAY, "upstream_error"),
            Error::Rewrite(_) | Error::Policy(_) => {
                (Status::INTERNAL_SERVER_ERROR, "configuration_error")
            }
            Error::NoTarget => (Status::SERVICE_UNAVAILABLE, "no_target"),
            _ => (Status::SERVICE_UNAVAILABLE, "unavailable"),
        };
        Self::new(status, code, error.to_string())
    }
}
