//! Prepare the effective standard request before pricing it. The channel
//! receives that request exactly once, after the target has been authorized.
use super::{Endpoint, Runtime, Target};
use crate::{
    Error,
    api::invalid,
    billing::policy,
    channel::{Failure, Refusal},
    convert::codec,
    engine::{Capture, Metering, access::Access, metering::Format, upstream},
    rewrite::{self, CallerHeaders, Direction, Facts, Unit},
    transport::{Body, Request, Response, StreamError},
};
use http::{
    HeaderMap,
    header::{AUTHORIZATION, CONTENT_LENGTH, CONTENT_TYPE, COOKIE, PROXY_AUTHORIZATION},
};
use serde_json::Value;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

/// What conditions see of the caller's headers. Take it before they are sanitized.
pub(super) fn caller_headers(rules: &rewrite::Rules, headers: &HeaderMap) -> CallerHeaders {
    rules.caller_headers(headers, crate::observability::is_secret_parameter)
}

pub(super) fn sanitize<B>(request: &mut Request<B>) {
    for name in [
        AUTHORIZATION,
        COOKIE,
        PROXY_AUTHORIZATION,
        http::header::ACCEPT_ENCODING,
        http::header::HOST,
    ] {
        request.headers.remove(name);
    }
    for name in [
        "x-api-key",
        "api-key",
        "x-goog-api-key",
        "gyrcora-organization",
        "x-gyrcora-session-id",
    ] {
        request.headers.remove(name);
    }
    if let Some(query) = &mut request.query {
        let kept: Vec<_> = query
            .split('&')
            .filter(|pair| {
                !form_urlencoded::parse(pair.as_bytes())
                    .next()
                    .is_some_and(|(key, _)| {
                        ["key", "api_key", "access_token", "x-goog-api-key"]
                            .iter()
                            .any(|name| key.eq_ignore_ascii_case(name))
                    })
            })
            .collect();
        if kept.is_empty() {
            request.query = None;
        } else if kept.len() != query.split('&').count() {
            *query = kept.join("&");
        }
    }
}

pub(super) fn select<'a>(
    access: &Access<'a>,
    target: &'a Target,
    channel: &'a str,
) -> Result<policy::Target<'a>, Error> {
    access
        .target(policy::Candidate {
            provider: &target.provider,
            channel,
            upstream_model: target.model.as_deref(),
        })
        .map_err(|_| Error::Forbidden)
}

pub(super) fn facts<'a>(
    access: &'a Access<'_>,
    selected: &'a policy::Target<'_>,
    target: &'a Target,
    streaming: bool,
) -> Result<Facts<'a>, Error> {
    Ok(Facts {
        streaming: Some(streaming),
        dialect: Some(target.operation.dialect().as_str()),
        operation: Some(target.operation.kind().as_str()),
        websocket: Some(target.operation.transport() == crate::protocol::Transport::WebSocket),
        ..access
            .facts(selected, &target.credential_id)
            .map_err(|_| Error::Forbidden)?
    })
}

impl Runtime {
    pub(super) fn edits(
        &self,
        rules: &policy::Applicable<'_, '_>,
        selected: &policy::Target<'_>,
    ) -> Result<rewrite::Rules, Error> {
        let names = rules.rewrites(selected);
        if names.is_empty() {
            return Ok(rewrite::Rules::default());
        }
        self.config
            .rewrites
            .select(&names)
            .map_err(|_| Error::Unavailable)
    }
}

/// Keep opaque uploads opaque. The channel is responsible for URL and
/// multipart model placement. JSON aliases are resolved before model edits.
pub(super) fn edit(
    context: &mut rewrite::Context,
    facts: &Facts<'_>,
    request: &mut Request,
    product: Option<&str>,
) -> Result<Option<String>, Error> {
    let mut model = None;
    let direction = Direction::Request;
    let alias = product != facts.model;
    let json = context.needs_json(direction, facts);
    let mut changed = false;
    let mut selector = "model";
    let mut parsed = None;
    let mut text: Option<String> = None;
    if let Body::Complete(bytes) = &request.body
        && !bytes.is_empty()
        && (alias || json)
        && upstream::format(&request.headers) == Format::Json
    {
        if context.needs_text(direction, facts) {
            text = String::from_utf8(bytes.to_vec()).ok();
        }
        let mut value: Value =
            serde_json::from_slice(bytes).map_err(|_| invalid("body", "invalid JSON"))?;
        if facts.operation == Some("create_interaction") && value.get("agent").is_some() {
            selector = "agent";
        }
        if alias
            && let Some(native) = facts.model
            && let Some(field) = value.get_mut(selector)
        {
            *field = Value::String(native.to_owned());
            text = text.and_then(|text| renamed(&text, selector, native));
            changed = true;
        }
        // Conditions of query edits read it too, so it is decoded before them.
        context.observe_request(&value);
        parsed = Some(value);
    } else if let Body::Complete(bytes) = &request.body
        && let Ok(sent) = std::str::from_utf8(bytes)
        && let Some(edited) = upstream::edit_text(context, direction, sent, facts)
    {
        request.body = Body::Complete(edited.into_bytes().into());
        request.headers.remove(CONTENT_LENGTH);
    }
    context.apply_with(direction, Unit::Query(&mut request.query), facts);
    if let Some(mut value) = parsed {
        let had_model = value.get(selector).is_some();
        if json
            && context.apply_with(
                direction,
                Unit::Json {
                    value: &mut value,
                    event: None,
                    text: text.map(Into::into),
                },
                facts,
            )
        {
            changed = true;
            if had_model || value.get(selector).is_some() {
                let id = value
                    .get(selector)
                    .and_then(Value::as_str)
                    .ok_or_else(|| Error::Rewrite("model edit removed the target".into()))?;
                if Some(id) != facts.model {
                    model = Some(id.to_owned());
                }
            }
        }
        if changed {
            let bytes =
                serde_json::to_vec(&value).map_err(|_| Error::Rewrite("invalid edit".into()))?;
            request.body = Body::Complete(bytes.into());
            request.headers.remove(CONTENT_LENGTH);
        }
    }
    context.apply_with(direction, Unit::Headers(&mut request.headers), facts);
    Ok(model)
}

/// Put the model into the text as it was sent, whose spacing a pattern can depend on.
fn renamed(text: &str, selector: &str, model: &str) -> Option<String> {
    let fields: std::collections::BTreeMap<String, &serde_json::value::RawValue> =
        serde_json::from_str(text).ok()?;
    let old = fields.get(selector)?.get();
    let start = old.as_ptr() as usize - text.as_ptr() as usize;
    let (before, after) = (&text[..start], &text[start + old.len()..]);
    Some(format!("{before}{}{after}", Value::from(model)))
}

pub(super) struct Exchange {
    pub response: Response,
    pub refusal: Option<Refusal>,
    pub context: rewrite::Context,
}

pub(super) struct Outgoing<'a> {
    pub request: Request,
    pub context: rewrite::Context,
    pub target: &'a Target,
    pub log: Option<Capture>,
}

pub(super) struct Prepared {
    supplement: Option<Arc<dyn crate::metering::Supplement>>,
    pub exchanges: Option<crate::engine::vendor::Exchanges>,
    send: super::endpoint::SendRequest,
    tap: Option<Box<crate::engine::metering::Tap>>,
    context: rewrite::Context,
}
impl Outgoing<'_> {
    pub fn prepare(mut self, endpoint: &dyn Endpoint, limit: usize) -> Result<Prepared, Error> {
        let mut tap = Metering::new(limit, drop)
            .start(self.target.operation)
            .map(Box::new);
        if let Some(tap) = &mut tap {
            if self.target.operation.kind() == crate::protocol::OperationKind::RetrieveVideo
                && self.target.operation.dialect() == crate::protocol::Dialect::OpenAi
                && let Some(id) = self.request.path.rsplit('/').next()
            {
                tap.meter.job(id);
            }
            let form = self
                .request
                .headers
                .get(CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .and_then(crate::metering::Multipart::new);
            if form.is_some() || upstream::format(&self.request.headers) == Format::Json {
                tap.request(&mut self.request.body, form);
            }
        }
        if let Some(log) = &self.log {
            log.upstream(self.target);
            log.rewrites(self.context.changed());
        }
        let send = if self.target.operation.transport() == crate::protocol::Transport::WebSocket {
            super::responses_socket::prepare(endpoint, self.target, self.request, self.log, limit)?
        } else {
            endpoint
                .prepare(self.target, self.request, self.log)
                .map_err(Error::Upstream)?
        };
        Ok(Prepared {
            supplement: endpoint.usage_supplement(),
            exchanges: endpoint.tracks_exchanges().then(Default::default),
            send,
            tap,
            context: self.context,
        })
    }
}

impl Prepared {
    pub async fn send(
        mut self,
        metering: Metering,
        event_limit: usize,
        limit: usize,
        mut facts: Facts<'_>,
    ) -> Result<Exchange, Error> {
        let mut tap = self.tap;
        if let Some(tap) = &mut tap {
            tap.attach(metering);
        }
        let result = match self.exchanges {
            Some(trace) => crate::engine::vendor::send(trace, limit, event_limit, self.send).await,
            None => self.send.await,
        };
        let (mut response, refusal) = match result {
            Ok(response) => (response, None),
            Err(Failure::Refused(refusal, reply)) => {
                let Response {
                    status,
                    headers,
                    body,
                } = *reply;
                let body = Body::Complete(body.into());
                let response = Response {
                    status,
                    headers,
                    body,
                };
                (response, Some(refusal))
            }
            Err(failure) => return Err(Error::Upstream(failure)),
        };
        facts.status = Some(response.status.as_u16());
        self.context.observe_reply(&response.headers);
        let direction = Direction::Response;
        if (upstream::format(&response.headers) == Format::Json
            && self.context.needs_json(direction, &facts))
            || (upstream::is_text(&response.headers) && self.context.needs_text(direction, &facts))
        {
            collect(&mut response, limit).await?;
        }
        if response.status.is_success()
            && let (Some(reader), Some(tap)) = (self.supplement, &mut tap)
        {
            tap.meter.supplement(reader, &response.headers);
        }
        upstream::observe_response(&mut response, &mut self.context, &facts, &mut tap);
        Ok(Exchange {
            response,
            refusal,
            context: self.context,
        })
    }
}

pub(super) async fn collect(response: &mut Response, limit: usize) -> Result<(), Error> {
    use futures_util::TryStreamExt;
    if let Body::Stream(stream) = &mut response.body {
        let mut bytes = bytes::BytesMut::new();
        while let Some(part) = stream.try_next().await.map_err(|_| {
            Error::Upstream(crate::channel::Failure::InvalidResponse(
                "invalid response body".into(),
            ))
        })? {
            if part.len() > limit - bytes.len() {
                return Err(Error::Limit);
            }
            bytes.extend_from_slice(&part);
        }
        response.body = Body::Complete(bytes.freeze());
    }
    Ok(())
}

/// Make the complete JSON body available for metadata and ownership checks.
pub(super) async fn json_object(
    request: &mut Request,
    limit: usize,
    optional: bool,
) -> Result<(), Error> {
    if upstream::format(&request.headers) != Format::Json {
        return Err(invalid("body", "expected an uncompressed JSON request"));
    }
    buffer(request, limit).await?;
    let Body::Complete(bytes) = &request.body else {
        return Err(Error::Unavailable);
    };
    if (optional && bytes.is_empty())
        || bytes.iter().find(|b| !b.is_ascii_whitespace()) == Some(&b'{')
    {
        Ok(())
    } else {
        Err(invalid("body", "expected a JSON object"))
    }
}

pub(super) async fn buffer(request: &mut Request, limit: usize) -> Result<(), Error> {
    let body = std::mem::replace(&mut request.body, Body::Complete(Default::default()));
    let bytes = codec::collect(body, limit).await.map_err(|e| match e {
        StreamError::Client(reason) => Error::ClientTransport(reason),
        StreamError::Cancelled => Error::Cancelled,
        _ => Error::Limit,
    })?;
    request.body = Body::Complete(bytes);
    Ok(())
}

/// A conversion ends a broken stream with an error event of its own.
pub(super) fn guard(response: &mut Response, broken: Arc<AtomicBool>) {
    use futures_util::StreamExt;
    if let Body::Stream(body) = &mut response.body {
        let stream = std::mem::replace(body, Box::pin(futures_util::stream::empty()));
        *body = Box::pin(stream.inspect(move |item| {
            if item.is_err() {
                broken.store(true, Ordering::Relaxed);
            }
        }));
    }
}

pub(super) fn track(
    response: &mut Response,
    flight: crate::engine::routing::Flight,
    start: std::time::Instant,
) {
    use crate::observability::{Format as WireFormat, OutputReader};
    use futures_util::StreamExt;
    if !response.status.is_success() {
        return;
    }
    let format = WireFormat::from_content_type(
        response
            .headers
            .get(CONTENT_TYPE)
            .and_then(|v| v.to_str().ok()),
    );
    let mut reader = OutputReader::new(&format);
    let mut observe = move |bytes: &[u8]| {
        if let Some(scan) = &mut reader {
            let mut first = false;
            scan.push(bytes, |signal| first |= signal.output);
            if first {
                flight.first_token(start.elapsed());
                reader = None;
            }
        }
    };
    match &mut response.body {
        Body::Complete(b) => observe(b),
        Body::Stream(body) => {
            let stream = std::mem::replace(body, Box::pin(futures_util::stream::empty()));
            *body = Box::pin(stream.inspect(move |item| {
                if let Ok(b) = item {
                    observe(b)
                }
            }));
        }
    }
}
