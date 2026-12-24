//! Bounded, opt-in execution history. Store rule names and outcomes, never payloads.
use crate::Redacted;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum Stage {
    Authentication,
    Admission,
    Scheduling,
    Conversion,
    RequestRewrite,
    Channel,
    Connect,
    Upload,
    ResponseHead,
    Download,
    ResponseRewrite,
    WebSocket,
    Settlement,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum ErrorKind {
    Authentication,
    Forbidden,
    RateLimited,
    Capacity,
    Timeout,
    Transport,
    Client,
    Upstream,
    Protocol,
    Conversion,
    Cancelled,
    AbnormalClose,
    #[serde(other)]
    Internal,
}

impl ErrorKind {
    pub fn http(status: u16) -> Self {
        match status {
            401 => Self::Authentication,
            403 => Self::Forbidden,
            408 | 504 => Self::Timeout,
            429 => Self::RateLimited,
            503 => Self::Capacity,
            400..=499 => Self::Client,
            _ => Self::Upstream,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "action")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "TraceAction"))]
pub enum Action {
    Authenticated,
    Selected,
    Rewrite { rule: Redacted },
    Converted { step: Redacted },
    Retry { reason: ErrorKind },
    Completed,
    Failed { reason: ErrorKind },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct TraceEvent {
    pub at_ms: i64,
    pub stage: Stage,
    pub action: Action,
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Trace {
    pub events: Vec<TraceEvent>,
    pub omitted: u64,
}

impl Trace {
    pub fn push(&mut self, event: TraceEvent) {
        if self.events.len() < 256 {
            self.events.push(event);
        } else {
            self.omitted += 1;
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Timing {
    pub sent_at_ms: Option<i64>,
    pub headers_at_ms: Option<i64>,
    pub first_output_at_ms: Option<i64>,
    pub last_output_at_ms: Option<i64>,
}

impl Timing {
    pub fn output(&mut self, at_ms: i64) {
        self.first_output_at_ms.get_or_insert(at_ms);
        self.last_output_at_ms = Some(at_ms);
    }

    pub fn ttft_ms(&self, started_at_ms: i64) -> Option<u64> {
        self.first_output_at_ms?
            .checked_sub(started_at_ms)?
            .try_into()
            .ok()
    }

    pub fn generation_ms(&self) -> Option<u64> {
        self.last_output_at_ms?
            .checked_sub(self.first_output_at_ms?)?
            .try_into()
            .ok()
    }

    /// Average after the first token. A single timestamp gives no rate.
    pub fn tokens_per_second(&self, output_tokens: u64) -> Option<f64> {
        let elapsed = self.generation_ms()?;
        (elapsed > 0 && output_tokens > 1)
            .then(|| (output_tokens - 1) as f64 * 1000.0 / elapsed as f64)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Traffic {
    pub request_bytes: u64,
    pub response_bytes: u64,
}
