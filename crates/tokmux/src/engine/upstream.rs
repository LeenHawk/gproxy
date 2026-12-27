//! One standard upstream request and its matching normalized response.
use super::metering::{Format, Metering, Tap};
use crate::{
    channel::{Channel, ChannelReply, Failure, Outbound, SocketChannel, Target},
    rewrite::{Context, Direction, Facts, Unit},
    transport::{Body, Handshake, Request, Response},
};
use http::{
    HeaderMap,
    header::{CONTENT_ENCODING, CONTENT_LENGTH, CONTENT_TYPE},
};
use std::borrow::Cow;

/// Both passthrough and converted calls enter here with the selected target's dialect.
/// Begin each call from the attempt's snapshot. Publish the returned context only after
/// successful completion, including any streamed events.
pub fn prepare<'a, C: Channel>(
    channel: &C,
    target: &'a Target,
    context: Context,
    facts: Facts<'a>,
    request: Request,
) -> Result<(Outbound, UpstreamReply<'a, C::Reply>), Failure> {
    prepare_with(channel, target, context, facts, request, None)
}

/// Observe the effective standard request and normalized response when enabled.
/// A transport error before normalization produces no report.
pub fn prepare_with<'a, C: Channel>(
    channel: &C,
    target: &'a Target,
    mut context: Context,
    facts: Facts<'a>,
    mut request: Request,
    metering: Option<Metering>,
) -> Result<(Outbound, UpstreamReply<'a, C::Reply>), Failure> {
    let mut tap = metering
        .and_then(|config| config.start(target.operation))
        .map(Box::new);
    let facts = target_facts(target, facts);
    rewrite(
        &mut context,
        Direction::Request,
        Some(&mut request.query),
        &mut request.headers,
        &mut request.body,
        &facts,
        &mut tap,
    );
    let (outbound, reply) = channel.prepare(target, request)?;
    Ok((
        outbound,
        UpstreamReply {
            reply,
            tap,
            context,
            facts,
        },
    ))
}

/// Apply handshake query and header rewrites. Frames are rewritten per turn.
pub fn prepare_connection<C: SocketChannel>(
    channel: &C,
    target: &Target,
    mut context: Context,
    facts: Facts<'_>,
    mut handshake: Handshake,
) -> Result<(Outbound<()>, C::Upgrade), Failure> {
    let facts = target_facts(target, facts);
    context.apply_with(
        Direction::Request,
        Unit::Query(&mut handshake.query),
        &facts,
    );
    context.apply_with(
        Direction::Request,
        Unit::Headers(&mut handshake.headers),
        &facts,
    );
    channel.prepare_connection(target, handshake)
}

fn target_facts<'a>(target: &'a Target, facts: Facts<'a>) -> Facts<'a> {
    Facts {
        dialect: Some(target.operation.dialect().as_str()),
        operation: Some(target.operation.kind().as_str()),
        websocket: Some(target.operation.transport() == crate::protocol::Transport::WebSocket),
        provider: Some(&target.provider),
        credential_id: Some(&target.credential_id),
        model: target.model.as_deref().or(facts.model),
        ..facts
    }
}

pub struct UpstreamReply<'a, R> {
    facts: Facts<'a>,
    reply: R,
    tap: Option<Box<Tap>>,
    context: Context,
}

impl<R: ChannelReply> UpstreamReply<'_, R> {
    pub(super) fn rewrites(&self) -> impl Iterator<Item = &str> {
        self.context.changed()
    }

    /// Carry the context into the record decoder for streamed replies.
    pub fn normalize(mut self, response: Response) -> Result<(Response, Context), Failure> {
        let mut response = self.reply.normalize(response)?;
        self.facts.status = Some(response.status.as_u16());
        self.context.observe_reply(&response.headers);
        observe_response(&mut response, &mut self.context, &self.facts, &mut self.tap);
        Ok((response, self.context))
    }
}

pub(super) fn observe_response(
    response: &mut Response,
    context: &mut Context,
    facts: &Facts<'_>,
    tap: &mut Option<Box<Tap>>,
) {
    if let Some(tap) = tap
        && tap.meter.operation().kind() == crate::protocol::OperationKind::CreateSpeech
        && response.status.is_success()
        && response
            .headers
            .get(CONTENT_TYPE)
            .and_then(|h| h.to_str().ok())
            .is_some_and(|mime| {
                mime.starts_with("audio/") || mime.starts_with("application/octet-stream")
            })
    {
        tap.meter.speech_returned();
    }
    rewrite(
        context,
        Direction::Response,
        None,
        &mut response.headers,
        &mut response.body,
        facts,
        tap,
    );
}
fn rewrite(
    context: &mut Context,
    direction: Direction,
    query: Option<&mut Option<String>>,
    headers: &mut HeaderMap,
    body: &mut Body,
    facts: &Facts<'_>,
    tap: &mut Option<Box<Tap>>,
) {
    let format = format(headers);
    // The bytes are shared, not copied.
    let sent = match &*body {
        Body::Complete(bytes) => Some(bytes.clone()),
        Body::Stream(_) => None,
    };
    let mut parsed = sent
        .as_deref()
        .filter(|_| format == Format::Json && context.needs_json(direction, facts))
        .and_then(|bytes| serde_json::from_slice(bytes).ok());
    if direction == Direction::Request
        && let Some(value) = &parsed
    {
        context.observe_request(value);
    }
    if let Some(query) = query {
        context.apply_with(direction, Unit::Query(query), facts);
    }
    if direction == Direction::Response
        && let Some(tap) = tap.take()
    {
        tap.response(body, format, parsed.as_ref());
    }
    let sent = sent
        .as_deref()
        .and_then(|bytes| std::str::from_utf8(bytes).ok());
    let changed = parsed.as_mut().is_some_and(|value| {
        let unit = Unit::Json {
            value,
            event: None,
            text: sent.map(Cow::Borrowed),
        };
        context.apply_with(direction, unit, facts)
    });
    let text = sent
        .filter(|_| parsed.is_none())
        .and_then(|text| edit_text(context, direction, text, facts));
    if direction == Direction::Request
        && let Some(tap) = tap
    {
        if let Some(value) = &parsed {
            tap.meter.json(crate::metering::Part::Request, value);
        } else if format == Format::Json {
            tap.request(body, None);
        } else if !headers.contains_key(CONTENT_ENCODING)
            && let Some(form) = headers
                .get(CONTENT_TYPE)
                .and_then(|h| h.to_str().ok())
                .and_then(crate::metering::Multipart::new)
        {
            tap.request(body, Some(form));
        }
    }
    context.apply_with(direction, Unit::Headers(headers), facts);
    let edited = parsed
        .filter(|_| changed)
        .map(|value| value.to_string())
        .or(text);
    if let Some(edited) = edited {
        *body = Body::Complete(edited.into_bytes().into());
        headers.remove(CONTENT_LENGTH);
    }
}

/// None if the text of a body that is not JSON stays the same.
pub(super) fn edit_text(
    context: &mut Context,
    direction: Direction,
    text: &str,
    facts: &Facts<'_>,
) -> Option<String> {
    if !context.needs_text(direction, facts) {
        return None;
    }
    let mut text = text.to_owned();
    context
        .apply_with(direction, Unit::Text(&mut text), facts)
        .then_some(text)
}

/// Whether a body is text that can be collected and edited as a whole.
pub(super) fn is_text(headers: &HeaderMap) -> bool {
    !headers.contains_key(CONTENT_ENCODING)
        && headers
            .get(CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .is_some_and(|mime| mime.starts_with("text/") && !mime.starts_with("text/event-stream"))
}

pub(super) fn format(headers: &HeaderMap) -> Format {
    if headers.contains_key(CONTENT_ENCODING) {
        return Format::Other;
    }
    let Some(content_type) = headers.get(CONTENT_TYPE) else {
        return Format::Json;
    };
    let Ok(value) = content_type.to_str() else {
        return Format::Other;
    };
    let mime = value.split_once(';').map_or(value, |(mime, _)| mime).trim();
    if mime.eq_ignore_ascii_case("application/json")
        || mime
            .rsplit_once('+')
            .is_some_and(|(_, suffix)| suffix.eq_ignore_ascii_case("json"))
    {
        Format::Json
    } else if mime.eq_ignore_ascii_case("text/event-stream") {
        Format::Sse
    } else {
        Format::Other
    }
}
