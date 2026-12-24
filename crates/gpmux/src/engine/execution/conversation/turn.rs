//! One response that extends a gateway conversation.
use super::{
    edit,
    record::{Fields, Items, raw},
};
use crate::{
    Error, StateError,
    convert::codec::{Event, Framing, Records as Frames},
    engine::{
        Target,
        execution::{
            exchange::collect,
            history::{event_type, fail},
            records::Records,
        },
        metering::Format,
        upstream,
    },
    transport::{Body, Response, StreamError},
};
use bytes::Bytes;
use http::header::CONTENT_LENGTH;
use serde::Deserialize;
use serde_json::{json, value::RawValue};
use std::sync::Arc;

#[derive(Clone)]
pub(in crate::engine::execution) struct Turn(Arc<Inner>);

struct Inner {
    records: Records,
    id: String,
    /// The items that this turn continues.
    revision: u64,
    input: Items,
}

impl Turn {
    pub(in crate::engine::execution) fn id(&self) -> &str {
        &self.0.id
    }

    pub(super) fn new(records: Records, id: String, revision: u64, input: Items) -> Self {
        Self(Arc::new(Inner {
            records,
            id,
            revision,
            input,
        }))
    }

    /// Add the finished turn before the client learns that it has finished.
    /// A turn that breaks off or fails leaves the conversation as it was.
    pub(in crate::engine::execution) async fn watch(
        &self,
        target: &Target,
        mut response: Response,
    ) -> Result<Response, Error> {
        if !response.status.is_success() {
            return Ok(response);
        }
        let limit = self.0.records.limit;
        response.headers.remove(CONTENT_LENGTH);
        if upstream::format(&response.headers) != Format::Sse {
            collect(&mut response, limit).await?;
            if let Body::Complete(bytes) = &mut response.body {
                self.commit(bytes).await?;
                *bytes = self.name(bytes)?;
            }
            return Ok(response);
        }
        let body = std::mem::replace(&mut response.body, Body::Complete(Bytes::new()));
        let state = (
            Frames::new(body, limit),
            self.clone(),
            target.provider.clone(),
        );
        response.body = Body::Stream(Box::pin(futures_util::stream::try_unfold(
            state,
            |(mut frames, turn, provider)| async move {
                let Some(frame) = frames.next(Framing::Sse).await? else {
                    return Ok(None);
                };
                let frame = turn.event(frame, &provider).await?;
                Ok(Some((frame, (frames, turn, provider))))
            },
        )));
        Ok(response)
    }

    async fn event(&self, frame: Bytes, provider: &str) -> Result<Bytes, StreamError> {
        let Some(event) = Event::parse(&frame) else {
            return Ok(frame);
        };
        let Some(kind) = event_type(&event) else {
            return Ok(frame);
        };
        let finished = matches!(kind.as_str(), "response.completed" | "response.incomplete");
        if !finished
            && !matches!(
                kind.as_str(),
                "response.created" | "response.queued" | "response.in_progress" | "response.failed"
            )
        {
            return Ok(frame);
        }
        let mut fields: Fields = serde_json::from_slice(&event.data).map_err(processing)?;
        let Some(response) = fields.get_mut("response") else {
            return Ok(frame);
        };
        let named = self.name(response.get().as_bytes()).map_err(processing)?;
        let stored = if finished {
            self.commit(&named).await
        } else {
            Ok(())
        };
        *response = serde_json::from_slice(&named).map_err(processing)?;
        let Err(error) = stored else {
            let data = serde_json::to_string(&fields).map_err(processing)?;
            return Ok(format!("event: {kind}\ndata: {data}\n\n").into());
        };
        tracing::error!(%error, provider, "conversation turn not stored");
        let mut event = serde_json::to_value(&fields).map_err(processing)?;
        fail(&mut event);
        Ok(format!("event: response.failed\ndata: {event}\n\n").into())
    }

    /// The upstream did not learn which conversation it answered.
    fn name(&self, response: &[u8]) -> Result<Bytes, Error> {
        let mut fields: Fields = serde_json::from_slice(response).map_err(|_| unreadable())?;
        fields.insert("conversation".into(), raw(&json!({"id": self.0.id}))?);
        let named = serde_json::to_vec(&fields).map_err(|_| Error::Unavailable)?;
        Ok(named.into())
    }

    async fn commit(&self, response: &[u8]) -> Result<(), Error> {
        #[derive(Deserialize)]
        struct Finished {
            status: Option<String>,
            #[serde(default)]
            output: Items,
        }
        let response: Finished = serde_json::from_slice(response).map_err(|_| unreadable())?;
        if !matches!(
            response.status.as_deref(),
            None | Some("completed" | "incomplete")
        ) {
            return Ok(());
        }
        let turn = &self.0;
        let output: Items = response.output.into_iter().filter(|i| whole(i)).collect();
        edit(
            &turn.records,
            &turn.id,
            super::open(&turn.records, &turn.id).await?,
            |conversation| {
                // The answer belongs to items that have changed since.
                if conversation.revision != turn.revision {
                    return Err(Error::State(StateError::Conflict));
                }
                conversation.append(turn.input.iter().chain(&output))
            },
        )
        .await
    }
}

/// The arguments of a truncated call are not complete.
fn whole(item: &RawValue) -> bool {
    #[derive(Deserialize)]
    struct Head {
        #[serde(rename = "type")]
        kind: String,
        status: Option<String>,
    }
    serde_json::from_str::<Head>(item.get()).is_ok_and(|head| {
        !head.kind.ends_with("_call") || head.status.as_deref() != Some("incomplete")
    })
}

fn unreadable() -> Error {
    crate::api::invalid_response("response", "not a Responses object")
}

fn processing(error: impl std::error::Error + Send + Sync + 'static) -> StreamError {
    StreamError::Processing(Box::new(error))
}
