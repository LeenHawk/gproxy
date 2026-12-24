//! Errors as a Responses connection reports them. Each one ends a single
//! response and carries the retry advice of its own upstream call.
use crate::{Error, StateError, channel, engine::duplex::describe};
use http::{HeaderMap, StatusCode, header::RETRY_AFTER};
use serde_json::{Value, json};

pub(super) struct Failure {
    status: u16,
    detail: Value,
    retry_after: Option<String>,
}

impl Failure {
    pub fn new(status: u16, code: &str, message: &str) -> Self {
        let detail = json!({ "type": defaults(status).0, "code": code, "message": message });
        Self {
            status,
            detail,
            retry_after: None,
        }
    }

    pub fn invalid(message: &str) -> Self {
        Self::new(400, "invalid_event", message)
    }

    pub fn error(error: &Error) -> Self {
        if let Error::Upstream(channel::Failure::Rejected(status)) = error {
            // The credential of the gateway was refused, not the caller's.
            let status = match *status {
                StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => StatusCode::BAD_GATEWAY,
                status => status,
            };
            let code = defaults(status.as_u16()).1;
            return Self::new(status.as_u16(), code, "upstream request failed");
        }
        if let Error::State(StateError::Conflict) = error {
            return Self::new(409, "conflict", &error.to_string());
        }
        let (status, kind, code, message) = describe(error);
        Self {
            status,
            detail: json!({ "type": kind, "code": code, "message": message }),
            retry_after: None,
        }
    }

    /// An HTTP reply that is no response.
    pub fn refused(status: StatusCode, headers: &HeaderMap, body: &[u8]) -> Self {
        let detail = serde_json::from_slice::<Value>(body)
            .ok()
            .and_then(|mut body| Some(body.get_mut("error")?.take()))
            .unwrap_or_default();
        let retry_after = headers.get(RETRY_AFTER).and_then(|v| v.to_str().ok());
        Self::complete(status.as_u16(), detail, retry_after.map(str::to_owned))
    }

    /// An SSE error has its fields at the top level or below `error`.
    pub fn event(data: &[u8]) -> Self {
        let mut event: Value = serde_json::from_slice(data).unwrap_or_default();
        let retry_after = event["headers"].as_object().and_then(|headers| {
            let mut headers = headers.iter();
            let (_, delay) = headers.find(|(name, _)| name.eq_ignore_ascii_case("retry-after"))?;
            match delay {
                Value::String(delay) => Some(delay.clone()),
                delay => Some(delay.as_u64()?.to_string()),
            }
        });
        let status = event["status"].take();
        let detail = match event.get_mut("error") {
            Some(error) if error.is_object() => error.take(),
            _ => json!({
                "code": event["code"].take(),
                "message": event["message"].take(),
                "param": event["param"].take(),
            }),
        };
        let status = [&status, &detail["code"]]
            .into_iter()
            .find_map(|v| v.as_u64().and_then(|n| u16::try_from(n).ok()))
            .filter(|status| (400..600).contains(status))
            .or_else(|| detail["code"].as_str().and_then(classify))
            .or_else(|| detail["type"].as_str().and_then(classify))
            .unwrap_or(500);
        Self::complete(status, detail, retry_after)
    }

    fn complete(status: u16, mut detail: Value, retry_after: Option<String>) -> Self {
        if !detail.is_object() {
            detail = json!({});
        }
        let (kind, code) = defaults(status);
        if !detail["type"].is_string() {
            detail["type"] = kind.into();
        }
        match &detail["code"] {
            Value::Null => detail["code"] = code.into(),
            Value::Number(number) => detail["code"] = number.to_string().into(),
            _ => {}
        }
        if !detail["message"].is_string() {
            detail["message"] = "upstream request failed".into();
        }
        Self {
            status,
            detail,
            retry_after,
        }
    }

    pub fn code(&self) -> &str {
        self.detail["code"].as_str().unwrap_or("server_error")
    }

    pub fn message(&self) -> &str {
        self.detail["message"].as_str().unwrap_or_default()
    }

    pub fn into_event(self) -> Value {
        let mut event = json!({ "type": "error", "status": self.status, "error": self.detail });
        if let Some(delay) = self.retry_after {
            event["headers"] = json!({ "retry-after": delay });
        }
        event
    }
}

fn defaults(status: u16) -> (&'static str, &'static str) {
    match status {
        401 => ("authentication_error", "invalid_api_key"),
        403 => ("permission_error", "access_denied"),
        404 => ("invalid_request_error", "not_found"),
        409 => ("conflict_error", "conflict"),
        413 => ("invalid_request_error", "request_too_large"),
        429 => ("rate_limit_error", "rate_limit_exceeded"),
        400..=499 => ("invalid_request_error", "invalid_request"),
        _ => ("server_error", "server_error"),
    }
}

fn classify(code: &str) -> Option<u16> {
    Some(match code {
        "rate_limit_error" | "rate_limit_exceeded" | "insufficient_quota" => 429,
        "authentication_error" | "invalid_api_key" => 401,
        "permission_error" => 403,
        "not_found_error" | "model_not_found" => 404,
        "request_too_large" => 413,
        "invalid_request_error" | "invalid_prompt" | "context_length_exceeded" => 400,
        "overloaded_error" => 503,
        "timeout_error" => 504,
        _ => return None,
    })
}
