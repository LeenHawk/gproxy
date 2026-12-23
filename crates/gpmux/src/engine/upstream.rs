//! One standard upstream request and its matching normalized response.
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
    mut context: Context,
    facts: Facts<'a>,
    mut request: Request,
) -> Result<(Outbound, UpstreamReply<'a, C::Reply>), Failure> {
    let facts = target_facts(target, facts);
    context.apply_with(Direction::Request, Unit::Query(&mut request.query), &facts);
    rewrite(
        &mut context,
        Direction::Request,
        &mut request.headers,
        &mut request.body,
        &facts,
    );
    let (outbound, reply) = channel.prepare(target, request)?;
    Ok((
        outbound,
        UpstreamReply {
            reply,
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
    context: Context,
}

impl<R: ChannelReply> UpstreamReply<'_, R> {
    /// Carry the context into the record decoder for streamed replies.
    pub fn normalize(mut self, response: Response) -> Result<(Response, Context), Failure> {
        let mut response = self.reply.normalize(response)?;
        self.facts.status = Some(response.status.as_u16());
        rewrite(
            &mut self.context,
            Direction::Response,
            &mut response.headers,
            &mut response.body,
            &self.facts,
        );
        Ok((response, self.context))
    }
}

fn rewrite(
    context: &mut Context,
    direction: Direction,
    headers: &mut HeaderMap,
    body: &mut Body,
    facts: &Facts<'_>,
) {
    let changed = context.needs_json(direction, facts)
        && rewrite_body(context, direction, headers, body, facts);
    context.apply_with(direction, Unit::Headers(headers), facts);
    if changed {
        headers.remove(CONTENT_LENGTH);
    }
}

/// Only complete JSON reaches this path. Stream codecs supply decoded events separately.
fn rewrite_body(
    context: &mut Context,
    direction: Direction,
    headers: &HeaderMap,
    body: &mut Body,
    facts: &Facts<'_>,
) -> bool {
    let Body::Complete(bytes) = body else {
        return false;
    };
    if headers.contains_key(CONTENT_ENCODING) || !is_json(headers) {
        return false;
    }
    let Ok(mut value) = serde_json::from_slice(bytes) else {
        return false;
    };
    let changed = context.apply_with(
        direction,
        Unit::Json {
            value: &mut value,
            event: None,
        },
        facts,
    );
    if changed {
        *bytes = value.to_string().into_bytes().into();
    }
    changed
}

fn is_json(headers: &HeaderMap) -> bool {
    let Some(content_type) = headers.get(CONTENT_TYPE) else {
        return true;
    };
    let Ok(value) = content_type.to_str() else {
        return false;
    };
    let mime = value.split_once(';').map_or(value, |(mime, _)| mime).trim();
    mime.eq_ignore_ascii_case("application/json")
        || mime
            .rsplit_once('+')
            .is_some_and(|(_, suffix)| suffix.eq_ignore_ascii_case("json"))
}
