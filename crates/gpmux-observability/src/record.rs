use crate::{
    Action, ErrorKind, Headers, Redacted, Redactor, Stage, Timing, Trace, TraceEvent, Traffic,
};
use http::{HeaderMap, Method, StatusCode};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "LogSide"))]
pub enum Side {
    /// Between the client and the gateway.
    Downstream,
    /// Between the gateway and a provider.
    Upstream,
}

/// The authenticated caller. Upstream records carry the caller they serve.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Identity {
    pub user_id: Option<String>,
    /// The ID of the API key, never the key itself.
    pub key_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub organization_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grant_id: Option<String>,
}

/// The boundary of deduplication. Equal content has unrelated IDs in two scopes.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Scope {
    Member(String),
    Grant(String),
    Key(String),
    User(String),
    /// A record without a known caller shares with no other record.
    Record(String),
}

/// One HTTP exchange, one WebSocket connection or one turn on a connection.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "LogRecord"))]
pub struct Record {
    /// Unique across both sides, chosen by the host.
    pub id: String,
    pub side: Side,
    pub identity: Identity,
    /// Only of downstream records.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(optional))]
    pub client_ip: Option<String>,
    pub exchange: Exchange,
    pub operation: Option<String>,
    pub model: Option<String>,
    pub provider: Option<String>,
    pub credential_id: Option<String>,
    pub attempt: Option<Attempt>,
    pub started_at_ms: i64,
    pub first_byte_at_ms: Option<i64>,
    #[serde(default)]
    pub timing: Timing,
    #[serde(default)]
    pub traffic: Traffic,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trace: Option<Trace>,
    pub ended_at_ms: Option<i64>,
    pub outcome: Outcome,
    pub error: Option<ErrorInfo>,
}

impl Record {
    pub fn new(
        id: impl Into<String>,
        side: Side,
        identity: Identity,
        exchange: Exchange,
        started_at_ms: i64,
    ) -> Self {
        Self {
            id: id.into(),
            side,
            identity,
            client_ip: None,
            exchange,
            operation: None,
            model: None,
            provider: None,
            credential_id: None,
            attempt: None,
            started_at_ms,
            first_byte_at_ms: None,
            timing: Timing::default(),
            traffic: Traffic::default(),
            trace: None,
            ended_at_ms: None,
            outcome: Outcome::InProgress,
            error: None,
        }
    }

    pub fn scope(&self) -> Scope {
        if let Some(id) = &self.identity.grant_id {
            return Scope::Grant(id.clone());
        }
        if let (Some(org), Some(user), None) = (
            &self.identity.organization_id,
            &self.identity.user_id,
            &self.identity.key_id,
        ) {
            return Scope::Member(format!("{}:{org}{user}", org.len()));
        }
        match &self.identity {
            Identity {
                key_id: Some(id), ..
            } if !id.is_empty() => Scope::Key(id.clone()),
            Identity {
                user_id: Some(id), ..
            } if !id.is_empty() => Scope::User(id.clone()),
            _ => Scope::Record(self.id.clone()),
        }
    }

    pub fn with_trace(mut self) -> Self {
        self.trace = Some(Trace::default());
        self
    }

    pub fn event(&mut self, at_ms: i64, stage: Stage, action: Action) {
        if let Some(trace) = &mut self.trace {
            trace.push(TraceEvent {
                at_ms,
                stage,
                action,
            });
        }
    }

    pub fn duration_ms(&self) -> Option<u64> {
        self.ended_at_ms?
            .checked_sub(self.started_at_ms)?
            .try_into()
            .ok()
    }

    pub fn ttft_ms(&self) -> Option<u64> {
        self.timing.ttft_ms(self.started_at_ms)
    }

    pub fn finish(&mut self, outcome: Outcome, ended_at_ms: i64) {
        self.outcome = outcome;
        self.ended_at_ms = Some(ended_at_ms);
    }

    /// Keep only what is needed to find and authorize the bodies.
    pub fn without_metadata(self) -> Self {
        let exchange = match self.exchange {
            Exchange::Http(_) => Exchange::Http(HttpExchange::default()),
            Exchange::WebSocket { .. } => Exchange::WebSocket {
                handshake: HttpExchange::default(),
                close_code: None,
            },
            turn @ Exchange::Turn { .. } => turn,
        };
        Self {
            ended_at_ms: self.ended_at_ms,
            outcome: self.outcome,
            ..Self::new(
                self.id,
                self.side,
                self.identity,
                exchange,
                self.started_at_ms,
            )
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum Exchange {
    Http(HttpExchange),
    WebSocket {
        handshake: HttpExchange,
        close_code: Option<u16>,
    },
    Turn {
        /// Record ID of the connection.
        connection_id: String,
        ordinal: u64,
    },
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct HttpExchange {
    pub method: String,
    pub url: Redacted,
    pub request_headers: Headers,
    pub status: Option<u16>,
    pub response_headers: Headers,
}

impl HttpExchange {
    pub fn new(redactor: &Redactor, method: &Method, url: &str, headers: &HeaderMap) -> Self {
        Self {
            method: method.to_string(),
            url: redactor.url(url),
            request_headers: redactor.request_headers(headers),
            ..Self::default()
        }
    }

    pub fn respond(&mut self, redactor: &Redactor, status: StatusCode, headers: &HeaderMap) {
        self.status = Some(status.as_u16());
        self.response_headers = redactor.response_headers(headers);
    }
}

/// Which try of a request an upstream exchange belongs to. One attempt may
/// perform several exchanges, for example a credential refresh and a retry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Attempt {
    pub id: String,
    pub ordinal: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum Outcome {
    InProgress,
    Succeeded,
    Failed,
    Cancelled,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct ErrorInfo {
    pub kind: ErrorKind,
    #[serde(default)]
    pub stage: Option<Stage>,
    pub message: Redacted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum Direction {
    Request,
    Response,
}

/// A body as known without loading it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct BodyInfo {
    pub direction: Direction,
    /// Zero unless one record holds several turns.
    pub turn: u64,
    pub state: BodyState,
    /// Bytes observed on the wire, including any that were not kept.
    pub size: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum BodyState {
    Complete,
    /// Interrupted, or longer than the capture limit.
    Partial,
    /// Not understood, so it could not be redacted. Only the size is known.
    Withheld,
    /// Removed by retention.
    Pruned,
}
