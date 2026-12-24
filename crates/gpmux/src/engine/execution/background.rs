//! A converted background request is still one ordinary, admitted HTTP call.
//! The worker keeps the caller's deadline and settlement handles. Cancellation
//! and the right to publish a completed turn compete for the same cache version.
mod journal;
use super::{
    conversation, exchange,
    history::Archive,
    interaction, now_ms,
    records::{self, Records, Stamp},
};
use crate::{
    Error, Reply, StateError,
    engine::Target,
    protocol::OperationKind as Kind,
    resource,
    transport::{Body, Request, Response},
};
use http::{StatusCode, header::CONTENT_LENGTH};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    future::Future,
    time::{Duration, Instant},
};
use tokio::sync::oneshot;

const KIND: &str = "background";
const HEARTBEAT_MS: i64 = 5_000;
const LOST_MS: i64 = HEARTBEAT_MS * 3;

#[derive(Serialize, Deserialize)]
struct State {
    deadline_ms: i64,
    #[serde(default)]
    heartbeat_ms: i64,
    #[serde(default)]
    journal: Option<journal::Progress>,
    phase: Phase,
    body: Value,
}

#[derive(Serialize, Deserialize, PartialEq, Eq)]
enum Phase {
    Running,
    Publishing,
    /// The history owns the final document. Keep the event index until deletion.
    Saved,
    Finished,
}

impl State {
    fn active(&self) -> bool {
        matches!(self.phase, Phase::Running | Phase::Publishing)
    }

    fn stale(&self) -> bool {
        let now = now_ms();
        self.active()
            && (now > self.deadline_ms + HEARTBEAT_MS
                || (self.heartbeat_ms != 0 && now - self.heartbeat_ms > LOST_MS))
    }

    fn stop(&mut self, status: &str) {
        self.phase = Phase::Finished;
        self.body["status"] = status.into();
        if status == "failed" {
            let error =
                json!({"code":"server_error","message":"Background generation failed or expired"});
            if self.body["object"] == "interaction" {
                self.body["errors"] = json!([error])
            } else {
                self.body["error"] = error;
            }
        }
    }
}

pub(super) struct Job {
    records: Records,
    id: String,
    interaction: bool,
    notify: Option<oneshot::Sender<Result<Reply, Error>>>,
    state: State,
    stamp: Option<Stamp>,
}

impl Job {
    pub fn new(
        records: Records,
        interaction: bool,
        stream: bool,
        deadline: Instant,
        notify: oneshot::Sender<Result<Reply, Error>>,
    ) -> Self {
        let id = if interaction {
            super::interaction::issue()
        } else {
            crate::convert::state::response_id()
        };
        let deadline_ms = now_ms().saturating_add(
            deadline
                .saturating_duration_since(Instant::now())
                .as_millis() as i64,
        );
        Self {
            records,
            id,
            interaction,
            notify: Some(notify),
            stamp: None,
            state: State {
                body: Value::Null,
                deadline_ms,
                heartbeat_ms: 0,
                journal: stream.then(journal::Progress::default),
                phase: Phase::Running,
            },
        }
    }

    pub fn prepare(&self, request: &mut Request) -> Result<&str, Error> {
        let Body::Complete(bytes) = &mut request.body else {
            return Err(Error::Unavailable);
        };
        let mut value: Value = serde_json::from_slice(bytes)
            .map_err(|_| crate::api::invalid("body", "expected JSON"))?;
        if value["store"] == false {
            return Err(crate::api::invalid(
                "store",
                "a background job needs storage",
            ));
        }
        if let Some(fields) = value.as_object_mut() {
            fields.remove("background");
            if self.state.journal.is_some() {
                fields.insert("stream".into(), true.into());
            }
        }
        *bytes = value.to_string().into();
        request.headers.remove(CONTENT_LENGTH);
        Ok(&self.id)
    }

    pub fn reserve(
        &mut self,
        reply: &mut crate::convert::Reply,
        turn: Option<&interaction::Turn>,
        conversation: Option<&conversation::Turn>,
    ) -> Result<(), Error> {
        let crate::convert::Reply::Generation(mapping) = reply else {
            return Err(Error::Unavailable);
        };
        let mut body = mapping.background(&self.id)?;
        if let Some(turn) = turn {
            turn.identify(&mut body);
        }
        if let Some(conversation) = conversation {
            body["conversation"] = json!({"id":conversation.id()});
        }
        self.state.body = body;
        Ok(())
    }

    pub fn started(&self) -> bool {
        self.stamp.is_some()
    }

    pub async fn start(&mut self, target: &Target) -> Result<(), Error> {
        let response = if self.state.journal.is_some() {
            self.announce().await?;
            journal::follow(self.records.clone(), self.id.clone(), 0, 0)
        } else {
            self.checkpoint().await?;
            records::json(StatusCode::OK, &self.state.body)?
        };
        // Delivery is independent of generation once admission has succeeded.
        let _ = self
            .notify
            .take()
            .ok_or(Error::Unavailable)?
            .send(Ok(Reply {
                target: Some(target.clone()),
                response,
            }));
        Ok(())
    }

    async fn checkpoint(&mut self) -> Result<(), Error> {
        self.state.heartbeat_ms = now_ms();
        let stamp = self
            .records
            .put(KIND, &self.id, self.stamp.as_ref(), &self.state)
            .await
            .map_err(|err| match err {
                Error::State(StateError::Conflict) => Error::Cancelled,
                other => other,
            })?;
        self.stamp = Some(stamp);
        Ok(())
    }

    /// The owner renews the job even while the provider is silent. A second
    /// process may cancel it, but cannot take over or resubmit the generation.
    pub async fn wait<T>(
        &mut self,
        work: impl Future<Output = Result<T, Error>>,
    ) -> Result<T, Error> {
        let mut work = std::pin::pin!(work);
        loop {
            tokio::select! {
                result = &mut work => return result,
                _ = tokio::time::sleep(Duration::from_millis(250)) => {}
            }
            if now_ms() - self.state.heartbeat_ms >= HEARTBEAT_MS {
                self.checkpoint().await?;
            } else if !self
                .records
                .get::<State>(KIND, &self.id)
                .await?
                .is_some_and(|(s, _)| s.phase == Phase::Running)
            {
                return Err(Error::Cancelled);
            }
        }
    }

    pub async fn publish(
        &mut self,
        response: &mut Response,
        turn: Option<&interaction::Turn>,
        conversation: Option<&conversation::Turn>,
    ) -> Result<(), Error> {
        if self.state.journal.is_some() {
            self.consume(response, turn, conversation).await?;
        } else {
            exchange::collect(response, self.records.limit).await?;
            if !self.interaction
                && let Body::Complete(bytes) = &mut response.body
            {
                let mut body: Value =
                    serde_json::from_slice(bytes).map_err(|_| Error::Unavailable)?;
                body["id"] = self.id.clone().into();
                body["background"] = true.into();
                *bytes = body.to_string().into();
                response.headers.remove(CONTENT_LENGTH);
            }
        }
        self.state.phase = Phase::Publishing;
        self.checkpoint().await
    }

    // No early reply was sent for a native job or a refusal before admission.
    pub async fn finish(mut self, result: Result<Reply, Error>) -> Result<(), Error> {
        if let Some(notify) = self.notify.take() {
            let _ = notify.send(result);
            return Ok(());
        }
        let Some(stamp) = self.stamp else {
            return Ok(());
        };
        if let Ok(Reply {
            response:
                Response {
                    status,
                    body: Body::Complete(bytes),
                    ..
                },
            ..
        }) = result
            && status.is_success()
            && self.state.phase == Phase::Publishing
        {
            let saved = if self.interaction {
                true
            } else {
                let body: Value = serde_json::from_slice(&bytes).map_err(|_| Error::Unavailable)?;
                if matches!(body["status"].as_str(), Some("completed" | "incomplete")) {
                    true
                } else {
                    self.state.body = body;
                    false
                }
            };
            if saved && self.state.journal.is_none() {
                return self.records.remove(KIND, &self.id, &stamp).await;
            }
            self.state.phase = if saved { Phase::Saved } else { Phase::Finished };
        } else {
            self.state.stop("failed");
        }
        self.records
            .put(KIND, &self.id, Some(&stamp), &self.state)
            .await?;
        if self.state.journal.is_some() {
            journal::wake(&self.records, &self.id).await;
        }
        Ok(())
    }
}

/// If publication won the race but its worker died just after committing
/// history, use that result. Otherwise the last durable page is all we have.
async fn load(records: &Records, id: &str) -> Result<Option<(State, Stamp)>, Error> {
    loop {
        let Some((mut state, stamp)) = records.get::<State>(KIND, id).await? else {
            return Ok(None);
        };
        if !state.stale() {
            return Ok(Some((state, stamp)));
        }
        let key = if interaction::issued(id) {
            "interaction"
        } else {
            "history"
        };
        if state.phase == Phase::Publishing
            && records
                .get::<serde::de::IgnoredAny>(key, id)
                .await?
                .is_some()
        {
            state.phase = Phase::Saved;
        } else {
            state.stop("failed");
        }
        match records.put(KIND, id, Some(&stamp), &state).await {
            Err(Error::State(StateError::Conflict)) => continue,
            result => return Ok(Some((state, result?))),
        }
    }
}

pub(super) async fn manage(
    records: &Records,
    kind: Kind,
    id: &str,
    request: Request,
    archive: Archive,
) -> Result<Response, Error> {
    let Some((mut state, mut stamp)) = load(records, id).await? else {
        return match kind {
            Kind::RetrieveResponse => {
                let response = archive.retrieve(id).await?;
                if journal::requested(&request, false)?.is_some() {
                    return Err(crate::api::invalid(
                        "stream",
                        "response was not created with streaming",
                    ));
                }
                Ok(response)
            }
            Kind::DeleteResponse => {
                archive.delete(id).await?;
                records::json(
                    StatusCode::OK,
                    &json!({"object":"response.deleted","id":id,"deleted":true}),
                )
            }
            Kind::CancelResponse => {
                archive.retrieve(id).await?;
                Err(Error::State(StateError::Conflict))
            }
            Kind::RetrieveInteraction => super::interaction::retrieve(records, id, request).await,
            Kind::DeleteInteraction => super::interaction::delete(records, id).await,
            Kind::CancelInteraction => {
                super::interaction::retrieve(records, id, request).await?;
                Err(Error::State(StateError::Conflict))
            }
            _ => Err(Error::Resource(resource::Error::NotFound)),
        };
    };
    if matches!(kind, Kind::RetrieveInteraction | Kind::RetrieveResponse)
        && let Some(first) = journal::requested(&request, interaction::issued(id))?
    {
        let progress = state
            .journal
            .as_ref()
            .ok_or_else(|| crate::api::invalid("stream", "job was not created with streaming"))?;
        return journal::resume(records, id, progress, first, state.active()).await;
    }
    match kind {
        Kind::CancelInteraction | Kind::CancelResponse => {
            // A page or heartbeat can win the first CAS. Retry only while
            // cancellation still precedes publication. The request deadline
            // bounds contention with the producer.
            while state.phase == Phase::Running {
                state.stop("cancelled");
                match records.put(KIND, id, Some(&stamp), &state).await {
                    Ok(_) => {
                        if state.journal.is_some() {
                            journal::wake(records, id).await;
                        }
                        break;
                    }
                    Err(Error::State(StateError::Conflict)) => {
                        (state, stamp) = load(records, id)
                            .await?
                            .ok_or(Error::Resource(resource::Error::NotFound))?;
                    }
                    Err(error) => return Err(error),
                }
            }
            if state.body["status"] != "cancelled" {
                return Err(Error::State(StateError::Conflict));
            }
        }
        Kind::DeleteInteraction | Kind::DeleteResponse => {
            if state.active() {
                return Err(Error::State(StateError::Conflict));
            }
            if state.phase == Phase::Saved {
                if kind == Kind::DeleteResponse {
                    archive.delete(id).await?;
                } else {
                    interaction::delete(records, id).await?;
                }
            }
            records.remove(KIND, id, &stamp).await?;
            if let Some(progress) = state.journal {
                progress.remove(records, id).await;
            }
            return if kind == Kind::DeleteResponse {
                records::json(
                    StatusCode::OK,
                    &json!({"object":"response.deleted","id":id,"deleted":true}),
                )
            } else {
                records::json(StatusCode::OK, &json!({}))
            };
        }
        Kind::RetrieveResponse if state.phase == Phase::Saved => return archive.retrieve(id).await,
        Kind::RetrieveInteraction if state.phase == Phase::Saved => {
            return interaction::retrieve(records, id, request).await;
        }
        _ => {}
    }
    if state.phase == Phase::Finished
        && let Some(progress) = state.journal
    {
        progress.restore(records, id, &mut state.body).await?;
    }
    records::json(StatusCode::OK, &state.body)
}
