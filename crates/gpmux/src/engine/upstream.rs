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
    let edit = matches!(body, Body::Complete(_)) && context.needs_json(direction, facts);
    let format = format(headers);
    let mut parsed = match &*body {
        Body::Complete(bytes) if format == Format::Json && edit => {
            serde_json::from_slice(bytes).ok()
        }
        _ => None,
    };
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
    let changed = parsed.as_mut().is_some_and(|value| {
        context.apply_with(direction, Unit::Json { value, event: None }, facts)
    });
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
    if changed && let Some(value) = parsed {
        *body = Body::Complete(value.to_string().into_bytes().into());
        headers.remove(CONTENT_LENGTH);
    }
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
