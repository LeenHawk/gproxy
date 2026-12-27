//! Runs the responses of one stream, one after the other. A steered response
//! is followed by its successor before the next request of the stream.
//!
//! Most responses are a single HTTP call that is forwarded as it is. An HTTP
//! upstream cannot take input for a running response, so accepted input waits
//! for the end of the call and goes into another one of the same response.
use super::{
    super::history::{Slot, event_type, fail, input},
    Create, Fields, Items, Output, Shared, StreamId,
    calls::Item,
    control::{Action, COMPLETED, Control, Steer, injected},
    failure::Failure,
    fields, raw,
    response::{Observed, Response, follow, is_stored},
    segment::{Part, Segment},
    tagged,
};
use crate::{
    Error, Route, StateError,
    convert::codec::Event,
    engine::{routing, settlement},
    resource,
};
use bytes::Bytes;
use serde::Deserialize;
use serde_json::{Value, json, value::RawValue};
use std::sync::Arc;
use tokio::sync::{mpsc, watch};

pub(super) struct Turn {
    pub shared: Arc<Shared>,
    pub stream: StreamId,
    pub controls: mpsc::Receiver<Control>,
    pub output: mpsc::Sender<Output>,
    /// Closed while no upstream work of this turn waits for its settlement.
    pub unsettled: Arc<watch::Sender<()>>,
}

enum Flow {
    Go,
    End,
    /// The successor of a steered response.
    Next(Box<Create>),
}

impl Turn {
    /// Hands back the controls that came too late.
    pub async fn run(mut self, create: Create) -> (StreamId, mpsc::Receiver<Control>) {
        let mut next = Some(create);
        while let Some(create) = next {
            next = self.respond(create).await;
        }
        (self.stream, self.controls)
    }

    async fn respond(&mut self, create: Create) -> Option<Create> {
        let mut response = self.begin(create).await?;
        loop {
            let part = async {
                match &mut response.segment {
                    Some(segment) => segment.next().await,
                    None => std::future::pending().await,
                }
            };
            let flow = tokio::select! {
                part = part => self.receive(&mut response, part).await,
                control = self.controls.recv() => match control {
                    Some(control) => self.control(&mut response, control).await,
                    None => Flow::End,
                },
            };
            match flow {
                Flow::Go => {}
                Flow::End => return None,
                Flow::Next(create) => return Some(*create),
            }
        }
    }

    async fn begin(&mut self, mut create: Create) -> Option<Response> {
        let fields = &mut create.fields;
        // A connection has no use for these fields of an HTTP request.
        fields.remove("background");
        fields.insert("stream".into(), raw(&true));
        if let Some(model) = &create.model {
            fields.insert("model".into(), raw(model));
        }
        if let Some(id) = &create.previous {
            fields.insert("previous_response_id".into(), raw(id));
        }
        let body = body(fields);
        if !create.generate {
            self.warm(create, body).await;
            return None;
        }
        let slot = Slot::default();
        let model = create.model.clone();
        let segment = Segment::new(&self.shared, model, body.clone(), slot.clone());
        Some(Response::new(create, body, slot, segment))
    }

    /// Answers without an upstream.
    async fn warm(&self, create: Create, body: Bytes) {
        let shared = &self.shared;
        let route = Route {
            model: create.model,
            resources: Vec::new(),
            ..shared.route.clone()
        };
        let warmed = settlement::dispatch(super::warm(
            shared.session(),
            shared.local.clone(),
            route,
            create.previous,
            body,
            is_stored(&create.fields),
        ));
        let response = match warmed.await {
            Ok(response) => response,
            Err(error) => return self.refuse(Failure::error(&error)).await,
        };
        let id = response["id"].as_str().map(str::to_owned);
        let mut created = response.clone();
        created["status"] = "in_progress".into();
        let created = json!({
            "type": "response.created",
            "sequence_number": 0,
            "response": created,
        });
        self.send(created, id).await;
        let completed = json!({
            "type": "response.completed",
            "sequence_number": 1,
            "response": response,
        });
        self.send(completed, None).await;
    }

    async fn send(&self, mut event: Value, created: Option<String>) {
        if let Some(stream) = &self.stream {
            event["stream_id"] = stream.as_str().into();
        }
        self.output(event.to_string(), created).await;
    }

    async fn output(&self, text: String, created: Option<String>) {
        let created = created.map(|id| (self.stream.clone(), id));
        // The connection that reads this also polls the turn.
        let _ = self.output.send(Output { text, created }).await;
    }

    async fn refuse(&self, failure: Failure) {
        self.send(failure.into_event(), None).await;
    }

    async fn emit(&self, response: &mut Response, mut event: Value) {
        event["sequence_number"] = response.next_sequence().into();
        self.send(event, None).await;
    }

    /// An event of the gateway shifts the numbers of all later ones.
    async fn insert(&self, response: &mut Response, event: Value) {
        response.rewritten = true;
        self.emit(response, event).await;
    }

    async fn receive(&mut self, response: &mut Response, part: Option<Part>) -> Flow {
        let event = match part {
            Some(Part::Event(event)) => event,
            Some(Part::Refused(failure)) => return self.fail(response, failure).await,
            Some(Part::Failed(error)) => {
                // The client then sends its whole input, without the reference.
                let error = match error {
                    Error::Resource(resource::Error::NotFound) if response.previous.is_some() => {
                        Error::State(StateError::Missing)
                    }
                    error => error,
                };
                return self.fail(response, Failure::error(&error)).await;
            }
            None => {
                let message = "the upstream ended the response early";
                let failure = Failure::new(502, "server_error", message);
                return self.fail(response, failure).await;
            }
        };
        if event.data == "[DONE]" {
            return Flow::Go;
        }
        let kind = event_type(&event).unwrap_or_default();
        // Deltas are forwarded unread.
        if kind.ends_with(".delta") {
            response.sequence += i64::from(!response.rewritten);
            return self.forward(response, &event, None).await;
        }
        if kind == "error" {
            return self.fail(response, Failure::event(&event.data)).await;
        }
        let Ok(seen) = serde_json::from_slice::<Observed>(&event.data) else {
            return self
                .fail(response, Failure::error(&Error::Unavailable))
                .await;
        };
        if !response.rewritten {
            response.sequence = seen.sequence_number.unwrap_or(response.sequence + 1);
        }
        match kind.as_str() {
            "response.created" => {
                let raw = seen.response.map_or("null", RawValue::get);
                let snapshot: Value = serde_json::from_str(raw).unwrap_or_default();
                let Some(id) = snapshot["id"].as_str().map(str::to_owned) else {
                    return self
                        .fail(response, Failure::error(&Error::Unavailable))
                        .await;
                };
                if !response.continued {
                    // Earlier turns can be in the input, or have another ID there.
                    let previous = snapshot["previous_response_id"].as_str();
                    response.renamed = previous != response.previous.as_deref();
                }
                let begun = match fields(raw.as_bytes()) {
                    Ok(mut fields) => {
                        fields.insert(
                            "previous_response_id".into(),
                            super::raw(&response.previous),
                        );
                        response.slot.begin(id.clone(), fields).await
                    }
                    Err(error) => Err(error),
                };
                if let Err(error) = begun {
                    return self.fail(response, Failure::error(&error)).await;
                }
                if response.continued {
                    return Flow::Go;
                }
                response.id = id.clone();
                response.snapshot = snapshot;
                response.origin = None;
                return self.forward(response, &event, Some(id)).await;
            }
            // The client has seen them for the first call.
            "response.in_progress" | "response.queued" if response.continued => return Flow::Go,
            "response.output_item.added" => {
                if let (Some(index), Some(item)) = (seen.output_index, seen.item) {
                    response.added(index, item);
                }
            }
            "response.output_item.done" => {
                if let Some(item) = seen.item {
                    response.finished(seen.output_index, item);
                }
            }
            "response.completed" | "response.incomplete" | "response.failed" => {
                return self.close(response, &event, &kind).await;
            }
            _ => {}
        }
        self.forward(response, &event, None).await
    }

    async fn forward(
        &mut self,
        response: &mut Response,
        event: &Event,
        created: Option<String>,
    ) -> Flow {
        // Only events with a response name the one before it.
        let whole = || {
            let kind = event_type(event).unwrap_or_default();
            matches!(
                kind.strip_prefix("response."),
                Some("created" | "queued" | "in_progress" | "completed" | "incomplete" | "failed")
            )
        };
        let text = if response.rewritten || response.renamed && whole() {
            response.rewrite(&event.data).map(|mut event| {
                if response.rewritten {
                    event["sequence_number"] = response.next_sequence().into();
                }
                if let Some(stream) = &self.stream {
                    event["stream_id"] = stream.as_str().into();
                }
                event.to_string()
            })
        } else {
            tagged(self.stream.as_deref(), &event.data)
        };
        match text {
            Some(text) => {
                self.output(text, created).await;
                Flow::Go
            }
            None => {
                self.fail(response, Failure::error(&Error::Unavailable))
                    .await
            }
        }
    }

    /// The last event of a call.
    async fn close(&mut self, response: &mut Response, event: &Event, kind: &str) -> Flow {
        #[derive(Default, Deserialize)]
        struct Terminal<'a> {
            #[serde(borrow)]
            response: Option<&'a RawValue>,
        }
        #[derive(Default, Deserialize)]
        struct Finished {
            #[serde(default)]
            output: Items,
        }
        let Some(segment) = response.segment.take() else {
            return Flow::End;
        };
        segment.drain().await;
        self.unsettled.closed().await;
        let status = kind.trim_start_matches("response.");
        // Nothing but the last event tells what a reply without a stream has.
        // Its client never knew an ID to send more input to.
        let streamed = !response.id.is_empty();
        let waiting = |response: &Response| {
            let open = response.calls.iter().any(|call| call.asynchronous);
            streamed && status == "completed" && (open || response.slot.has_input())
        };
        let terminal: Terminal = serde_json::from_slice(&event.data).unwrap_or_default();
        let raw = terminal.response.map_or("null", RawValue::get);
        if streamed && !response.continued && !waiting(response) {
            if status == "failed" {
                response.slot.discard().await;
            } else if let Err(error) = response.slot.finish(raw.as_bytes()).await {
                tracing::error!(%error, "response not stored");
                let Some(mut event) = response.rewrite(&event.data) else {
                    return self.fail(response, Failure::error(&error)).await;
                };
                fail(&mut event);
                self.emit(response, event).await;
                return Flow::End;
            }
            self.forward(response, event, None).await;
            return Flow::End;
        }
        let mut state: Value = serde_json::from_str(raw).unwrap_or_default();
        if !state.is_object() {
            return self
                .fail(response, Failure::error(&Error::Unavailable))
                .await;
        }
        if !streamed {
            let id = state["id"].as_str().unwrap_or_default().to_owned();
            let begun = match fields(raw.as_bytes()) {
                Ok(fields) => response.slot.begin(id.clone(), fields).await,
                Err(error) => Err(error),
            };
            if let Err(error) = begun {
                return self.fail(response, Failure::error(&error)).await;
            }
            response.id = id;
        }
        let finished: Finished = serde_json::from_str(raw).unwrap_or_default();
        response.end(finished.output);
        response.measure(&state["usage"]);
        if status == "failed" {
            response.report(&mut state, status);
            response.slot.discard().await;
            self.emit(response, json!({ "type": kind, "response": state }))
                .await;
            return Flow::End;
        }
        if waiting(response) {
            if response.calls.is_empty() {
                return self.proceed(response).await;
            }
            // Input without a result cannot stand between a call and its
            // result. The client has to finish this response to answer it.
            if response.answers || response.calls.iter().any(|call| call.asynchronous) {
                let mut seen = state.clone();
                response.report(&mut seen, "in_progress");
                if let Err(error) = response.slot.describe(&seen) {
                    return self.fail(response, Failure::error(&error)).await;
                }
                response.snapshot = state;
                return Flow::Go;
            }
        }
        self.finish(response, state, status, None).await;
        Flow::End
    }

    /// Send the accepted input in another call of the same response.
    async fn proceed(&mut self, response: &mut Response) -> Flow {
        match self.next_call(response) {
            Ok(()) => Flow::Go,
            Err(error) => self.fail(response, Failure::error(&error)).await,
        }
    }

    fn next_call(&self, response: &mut Response) -> Result<(), Error> {
        let input = response.slot.next(response.conversation)?;
        response.advance();
        response.sent = body(&follow(fields(&response.body)?, &input));
        response.segment = Some(Segment::new(
            &self.shared,
            response.model.clone(),
            response.sent.clone(),
            response.slot.clone(),
        ));
        Ok(())
    }

    /// Save the response, then tell the client that it is over.
    async fn finish(
        &self,
        response: &mut Response,
        mut state: Value,
        status: &str,
        reason: Option<&str>,
    ) -> bool {
        if let Some(reason) = reason {
            state["incomplete_details"] = json!({ "reason": reason });
        }
        response.report(&mut state, status);
        // The history has the output already.
        let output = state["output"].take();
        let saved = response.slot.save(state.to_string().as_bytes()).await;
        state["output"] = output;
        let mut event = json!({ "type": format!("response.{status}"), "response": state });
        if let Err(error) = &saved {
            tracing::error!(%error, "response not stored");
            fail(&mut event);
        }
        self.emit(response, event).await;
        saved.is_ok()
    }

    /// Ends one response. Other streams and earlier turns are not affected.
    async fn fail(&mut self, response: &mut Response, failure: Failure) -> Flow {
        self.stop(response).await;
        response.slot.discard().await;
        let steers = [response.steer.take(), response.origin.take()];
        for steer in steers.into_iter().flatten() {
            let event = steer.failed(failure.code(), failure.message());
            self.emit(response, event).await;
        }
        self.refuse(failure).await;
        Flow::End
    }

    /// Dropping a call cancels the upstream request. Its leases are back once
    /// it is settled, and the next call may need them.
    async fn stop(&self, response: &mut Response) {
        if response.segment.take().is_some() {
            response.measured = false;
        }
        self.unsettled.closed().await;
    }

    /// Finished items stay valid, and what was generated so far is billed.
    async fn cut(&self, response: &mut Response) {
        self.stop(response).await;
        for (index, item) in std::mem::take(&mut response.open) {
            let event = json!({
                "type": "response.output_item.interrupted",
                "response_id": response.id,
                "item_id": item,
                "output_index": index,
            });
            self.emit(response, event).await;
        }
    }

    async fn control(&mut self, response: &mut Response, control: Control) -> Flow {
        if control.response != response.id {
            let message = "the response has already completed";
            return self.reject(response, &control, COMPLETED, message).await;
        }
        match control.action {
            Action::Interrupt => self.interrupt(response).await,
            Action::Steer => self.steer(response, control).await,
            Action::Inject => self.inject(response, control).await,
        }
    }

    async fn reject(
        &self,
        response: &mut Response,
        control: &Control,
        code: &str,
        message: &str,
    ) -> Flow {
        response.rewritten = true;
        let event = control.refusal(code, message, response.next_sequence());
        self.send(event, None).await;
        Flow::Go
    }

    async fn interrupt(&mut self, response: &mut Response) -> Flow {
        let accepted = json!({
            "type": "response.interrupt.accepted",
            "response_id": response.id,
        });
        self.emit(response, accepted).await;
        self.cut(response).await;
        if let Some(steer) = response.steer.take() {
            let event = steer.failed("interrupted", "the response was interrupted");
            self.emit(response, event).await;
        }
        let state = std::mem::take(&mut response.snapshot);
        self.finish(response, state, "incomplete", Some("interrupted"))
            .await;
        Flow::End
    }

    /// Cut the response off and let another one follow the new direction.
    async fn steer(&mut self, response: &mut Response, mut control: Control) -> Flow {
        if response.steer.is_some() {
            let message = "a successor already waits for tool results";
            let code = "steering_in_progress";
            return self.reject(response, &control, code, message).await;
        }
        let Some(steer) = Steer::read(&mut control) else {
            let message = "expected text or user messages as input";
            return self
                .reject(response, &control, "invalid_event", message)
                .await;
        };
        // Do not give up a running response for one that is not allowed.
        if let Err(error) = self.admit(response.model.clone()).await {
            let failure = Failure::error(&error);
            let event = steer.failed(failure.code(), failure.message());
            self.insert(response, event).await;
            return Flow::Go;
        }
        response.permits.push(control.permit);
        self.insert(response, steer.accepted()).await;
        self.cut(response).await;
        if response.calls.is_empty() {
            return self.succeed(response, steer).await;
        }
        let required = response.calls.iter().map(|call| call.required()).collect();
        self.emit(response, steer.pending(required)).await;
        response.steer = Some(steer);
        Flow::Go
    }

    /// Whether the caller may still send this request to some target. Limits
    /// are reserved when the successor starts.
    async fn admit(&self, model: Option<String>) -> Result<(), Error> {
        let session = self.shared.session();
        let route = Route {
            model,
            resources: Vec::new(),
            ..self.shared.route.clone()
        };
        settlement::dispatch(async move {
            let deadline = session.begin()?;
            let checked = session.check(&route, deadline.into_std());
            tokio::time::timeout_at(deadline, checked)
                .await
                .map_err(|_| Error::Limit)?
                .map(drop)
        })
        .await
    }

    async fn succeed(&mut self, response: &mut Response, steer: Steer) -> Flow {
        let create = self.successor(response, &steer);
        let state = std::mem::take(&mut response.snapshot);
        let saved = self
            .finish(response, state, "incomplete", Some("steered"))
            .await;
        match create {
            Ok(mut create) if saved => {
                create.origin = Some(steer);
                Flow::Next(Box::new(create))
            }
            _ => {
                let message = "the response could not be stored";
                let event = steer.failed("server_error", message);
                self.emit(response, event).await;
                Flow::End
            }
        }
    }

    fn successor(&self, response: &mut Response, steer: &Steer) -> Result<Create, Error> {
        let first = fields(&response.body)?;
        let mut items = Items::new();
        if response.conversation {
            // The conversation only has calls that finished.
            let (output, late) = response.slot.rest();
            if let Some(output) = output {
                items = input(fields(&response.sent)?.remove("input"))?;
                let portable = |item: &_| Item::read(item).is_none_or(|item| item.is_portable());
                items.extend(output.into_iter().filter(|item| portable(item)));
            }
            items.extend(late);
        }
        items.extend(steer.items.iter().cloned());
        Ok(Create {
            stream: self.stream.clone(),
            model: response.model.clone(),
            generate: true,
            fields: follow(first, &items),
            previous: (!response.conversation).then(|| response.id.clone()),
            permits: std::mem::take(&mut response.permits),
            origin: None,
        })
    }

    async fn inject(&mut self, response: &mut Response, control: Control) -> Flow {
        let accepted = match injected(control.input.as_deref()) {
            Some(items) => self.accept(response, items),
            None => Err("expected an array of input items"),
        };
        if let Err(message) = accepted {
            return self
                .reject(response, &control, "invalid_event", message)
                .await;
        }
        response.permits.push(control.permit);
        let created = json!({
            "type": "response.inject.created",
            "response_id": response.id,
        });
        self.insert(response, created).await;
        if response.segment.is_some() || !response.calls.is_empty() {
            return Flow::Go;
        }
        match response.steer.take() {
            Some(steer) => self.succeed(response, steer).await,
            None => self.proceed(response).await,
        }
    }

    /// Accepts all items or none. A result has to answer a call of this
    /// response that has none yet.
    fn accept(&self, response: &mut Response, items: Items) -> Result<(), &'static str> {
        if !response.slot.is_native()
            && !routing::references(&references(&items)).is_ok_and(|r| r.is_empty())
        {
            return Err("references cannot be injected into a converted response");
        }
        let mut answered = Vec::new();
        for item in &items {
            let item = Item::read(item).ok_or("expected input items")?;
            if !item.is_result() {
                continue;
            }
            let call = response.calls.iter().enumerate();
            let call = call
                .filter(|(index, _)| !answered.contains(index))
                .find(|(_, call)| call.answered_by(&item));
            let (index, _) = call.ok_or("the result does not match an outstanding call")?;
            answered.push(index);
        }
        response.answers |= !answered.is_empty();
        let mut index = 0;
        response.calls.retain(|_| {
            index += 1;
            !answered.contains(&(index - 1))
        });
        response.slot.accept(items);
        Ok(())
    }
}

fn body(fields: &Fields) -> Bytes {
    serde_json::to_vec(fields).expect("raw JSON fields").into()
}

fn references(items: &Items) -> Vec<u8> {
    json!({ "input": items }).to_string().into_bytes()
}
