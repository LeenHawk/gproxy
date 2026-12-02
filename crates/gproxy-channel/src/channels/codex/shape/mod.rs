//! Codex HTTP request adaptations. The Core already selected the model.
pub(super) mod images;
mod responses;
pub(super) mod tools;

use gproxy_protocol::connection::{Bytes, WsFrame};
use gproxy_upstream::UpstreamError;
use serde_json::Value;
use std::borrow::Cow;

pub(super) fn request(
    body: &Bytes,
    headers: &http::HeaderMap,
) -> Result<(Bytes, tools::Aliases), UpstreamError> {
    responses::request(body, headers)
}

/// The backend names the fast tier `priority`; the CLI reads `fast` only as
/// a config alias and sends `priority` (openai/codex
/// `ServiceTier::request_value`). This covers bodies that skip [`request`]:
/// a passthrough Responses body, or a `response.create` frame at its top
/// level and in its nested `response`. `None` leaves the input unchanged.
fn priority_tier(bytes: &[u8]) -> Option<String> {
    if !bytes.windows(6).any(|window| window == b"\"fast\"") {
        return None;
    }
    let mut body = serde_json::from_slice::<Value>(bytes).ok()?;
    let mut changed = fast_to_priority(&mut body);
    if let Some(response) = body.get_mut("response") {
        changed |= fast_to_priority(response);
    }
    changed.then(|| body.to_string())
}

fn fast_to_priority(body: &mut Value) -> bool {
    match body.get_mut("service_tier") {
        Some(tier) if tier.as_str() == Some("fast") => {
            *tier = Value::String("priority".into());
            true
        }
        _ => false,
    }
}

pub(super) fn priority_tier_body(bytes: Bytes) -> Bytes {
    priority_tier(&bytes).map_or(bytes, Bytes::from)
}

pub(super) fn priority_tier_frame(frame: WsFrame) -> WsFrame {
    match frame {
        WsFrame::Text(text) => WsFrame::Text(priority_tier(text.as_bytes()).unwrap_or(text)),
        WsFrame::Binary(bytes) => WsFrame::Binary(priority_tier_body(bytes)),
        other => other,
    }
}

/// `x-codex-routing-hint` as the CLI builds it, from the body as sent: the
/// model after variants and rewrites, and the final tier.
pub(super) fn routing_hint(bytes: &[u8]) -> Option<String> {
    #[derive(serde::Deserialize)]
    struct Fields<'a> {
        #[serde(borrow, default)]
        model: Option<Cow<'a, str>>,
        #[serde(borrow, default)]
        service_tier: Option<Cow<'a, str>>,
    }
    let fields: Fields<'_> = serde_json::from_slice(bytes).ok()?;
    let model = fields.model.filter(|model| !model.trim().is_empty())?;
    Some(
        match fields.service_tier.filter(|tier| !tier.trim().is_empty()) {
            Some(tier) => format!("model={model};tier={tier}"),
            None => format!("model={model}"),
        },
    )
}

fn invalid(error: impl std::fmt::Display) -> UpstreamError {
    UpstreamError::InvalidRequest(format!("Codex Responses request: {error}"))
}

#[cfg(test)]
mod tests {
    #[test]
    fn routing_hint_follows_model_and_tier() {
        assert_eq!(
            super::routing_hint(br#"{"model":"gpt-5.3-codex"}"#).as_deref(),
            Some("model=gpt-5.3-codex")
        );
        assert_eq!(
            super::routing_hint(br#"{"model":"gpt-5.3-codex","service_tier":"priority"}"#)
                .as_deref(),
            Some("model=gpt-5.3-codex;tier=priority")
        );
        assert_eq!(super::routing_hint(br#"{}"#), None);
    }
}
