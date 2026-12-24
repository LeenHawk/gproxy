//! Rewrite streamed SSE and NDJSON replies one complete record at a time.
//! Upstream is polled only once every buffered record has been delivered.
use crate::{
    Error,
    channel::Failure,
    convert::codec::{Framing, Records, field, lines, payload},
    observability::Format,
    rewrite::{Context, Direction, Facts, Unit},
    transport::{Body, Response, StreamError},
};
use bytes::Bytes;
use futures_util::stream;
use http::header::{CONTENT_ENCODING, CONTENT_LENGTH, CONTENT_TYPE};
use serde_json::Value;

/// Apply response rules to a normalized reply, leaving it untouched if none can match.
/// The limit bounds one record. A longer record fails the stream.
pub fn rewrite_stream(
    response: &mut Response,
    context: Context,
    facts: Facts<'_>,
    limit: usize,
) -> Result<(), Error> {
    if let Some(framing) = framing(response, &context, &facts)? {
        install(
            response,
            context,
            &facts,
            limit,
            Some(framing),
            None,
            |_| {},
        );
    }
    Ok(())
}

/// Also hand over the context once the body has been read to a clean end.
/// A failed or abandoned stream drops it. A complete body without records to
/// rewrite finishes before this returns.
pub fn rewrite_stream_with(
    response: &mut Response,
    context: Context,
    facts: Facts<'_>,
    limit: usize,
    finish: impl FnOnce(Context) + Send + 'static,
) -> Result<(), Error> {
    let framing = framing(response, &context, &facts)?;
    if framing.is_none() && matches!(response.body, Body::Complete(_)) {
        finish(context);
    } else {
        install(response, context, &facts, limit, framing, None, finish);
    }
    Ok(())
}

/// None if no record needs decoding.
fn framing(
    response: &Response,
    context: &Context,
    facts: &Facts<'_>,
) -> Result<Option<Framing>, Error> {
    let content_type = response.headers.get(CONTENT_TYPE);
    let framing = match Format::from_content_type(content_type.and_then(|v| v.to_str().ok())) {
        Format::Sse => Framing::Sse,
        Format::JsonLines => Framing::Lines,
        _ => return Ok(None),
    };
    if !context.needs_json(Direction::Response, &with_status(response, facts)) {
        return Ok(None);
    }
    if response.headers.contains_key(CONTENT_ENCODING) {
        return Err(Error::Upstream(Failure::InvalidResponse(
            "cannot rewrite a compressed event stream".into(),
        )));
    }
    Ok(Some(framing))
}

fn with_status<'a>(response: &Response, facts: &Facts<'a>) -> Facts<'a> {
    Facts {
        status: Some(response.status.as_u16()),
        ..*facts
    }
}

pub(super) struct Continuation {
    pub interaction: bool,
    pub cache: std::sync::Arc<dyn crate::cache::Cache>,
    pub identity: crate::billing::Identity,
    pub credential: String,
    pub ttl: std::time::Duration,
}

/// Bind every ID before releasing the event that a later request can take it
/// from: the response with its first event, its items with the final one.
/// Without any edits, records keep their bytes, and once the upstream says that
/// it stores nothing they are not even framed.
pub(super) fn responses(
    response: &mut Response,
    context: Context,
    facts: Facts<'_>,
    limit: usize,
    owner: Continuation,
) -> Result<(), Error> {
    if response.headers.contains_key(CONTENT_ENCODING) {
        return Err(Error::Upstream(Failure::InvalidResponse(
            "compressed Responses stream".into(),
        )));
    }
    let edits = framing(response, &context, &facts)?;
    install(response, context, &facts, limit, edits, Some(owner), |_| {});
    Ok(())
}

fn install(
    response: &mut Response,
    mut context: Context,
    facts: &Facts<'_>,
    limit: usize,
    framing: Option<Framing>,
    owner: Option<Continuation>,
    finish: impl FnOnce(Context) + Send + 'static,
) {
    if framing.is_some() {
        context.retain(&with_status(response, facts));
        response.headers.remove(CONTENT_LENGTH);
    }
    let body = std::mem::replace(&mut response.body, Body::Complete(Bytes::new()));
    let edited = Edited {
        records: Records::new(body, limit),
        context,
        framing,
        owner,
        bound: false,
    };
    response.body = Body::Stream(Box::pin(stream::try_unfold(
        (edited, finish),
        |(mut edited, finish)| async move {
            let Some(bytes) = edited.next().await? else {
                finish(edited.context);
                return Ok(None);
            };
            Ok(Some((bytes, (edited, finish))))
        },
    )));
}

struct Edited {
    records: Records,
    context: Context,
    /// None once nothing is left to bind.
    owner: Option<Continuation>,
    /// Whether the response itself is bound.
    bound: bool,
    framing: Option<Framing>,
}

impl Edited {
    async fn next(&mut self) -> Result<Option<Bytes>, StreamError> {
        let binding = self.owner.as_ref().map(|_| Framing::Sse);
        let Some(framing) = self.framing.or(binding) else {
            return self.records.chunk().await;
        };
        let Some(record) = self.records.next(framing).await? else {
            return Ok(None);
        };
        self.bind(&record)
            .await
            .map_err(|e| StreamError::Processing(Box::new(e)))?;
        if self.framing.is_none() {
            return Ok(Some(record));
        }
        let edited = rewrite(&mut self.context, framing, &record);
        Ok(Some(edited.map_or(record, Bytes::from)))
    }

    /// Only the few events that carry the whole response reach the cache.
    async fn bind(&mut self, record: &[u8]) -> Result<(), Error> {
        use super::routing::{self, Issued};
        let Some(owner) = &self.owner else {
            return Ok(());
        };
        let (name, data) = payload(Framing::Sse, record);
        if name.is_some_and(|name| name.ends_with(".delta")) {
            return Ok(());
        }
        if owner.interaction {
            #[derive(serde::Deserialize)]
            struct Interaction {
                id: String,
            }
            #[derive(serde::Deserialize)]
            struct Event {
                interaction: Option<Interaction>,
                interaction_id: Option<String>,
            }
            if let Ok(event) = serde_json::from_slice::<Event>(&data)
                && let Some(id) = event.interaction.map(|i| i.id).or(event.interaction_id)
            {
                routing::bind(
                    &*owner.cache,
                    &owner.identity,
                    &crate::Resource::Interaction(id),
                    &owner.credential,
                    owner.ttl,
                )
                .await?;
                self.owner = None;
            }
            return Ok(());
        }
        let Some(mut response) = Issued::from_event(&data) else {
            return Ok(());
        };
        let (cache, credential) = (&*owner.cache, owner.credential.as_str());
        if !self.bound {
            let resource = crate::Resource::Response(std::mem::take(&mut response.id));
            routing::bind(cache, &owner.identity, &resource, credential, owner.ttl).await?;
            self.bound = true;
        }
        let stored = response.stored();
        response
            .hold(cache, &owner.identity, credential, owner.ttl)
            .await?;
        if !stored {
            self.owner = None;
        }
        Ok(())
    }
}

/// None keeps the original bytes, including comments, `[DONE]` and other non-JSON data.
fn rewrite(context: &mut Context, framing: Framing, record: &[u8]) -> Option<Vec<u8>> {
    let (name, data) = payload(framing, record);
    let mut value: Value = serde_json::from_slice(&data).ok()?;
    let name = name.or_else(|| Some(value.get("type")?.as_str()?.to_owned().into()));
    let unit = Unit::Json {
        value: &mut value,
        event: name.as_deref(),
    };
    if !context.apply(Direction::Response, unit) {
        return None;
    }
    let mut value = Some(value);
    let mut output = Vec::with_capacity(record.len());
    for line in lines(record) {
        if framing == Framing::Sse && field(line, b"data").is_none() {
            output.extend_from_slice(line);
        } else if let Some(value) = value.take() {
            if framing == Framing::Sse {
                output.extend_from_slice(b"data: ");
            }
            output.extend_from_slice(value.to_string().as_bytes());
            output.extend_from_slice(&line[line.trim_ascii_end().len()..]);
        }
    }
    Some(output)
}
