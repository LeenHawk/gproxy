//! The provider half. It assigns events to turns, admits work that the
//! provider starts by itself and settles a turn before its last event is
//! delivered.
use super::{
    Context, Signal,
    unit::{Evidence, Native, Open, Unit, unmeasured},
    wire::{Helpers, Response, Server, Session, answers_control, close, payload},
};
use crate::{
    Error,
    engine::{
        capture::now_ms,
        routing::{resource_key, unavailable},
    },
    metering::{Completeness, Metric, RequestFacts, SocketMeter, SocketUnit, SocketUsage},
    observability::Timing,
    protocol::{Dialect, OperationKind},
    store::ledger::Outcome,
    transport::{Frame, Incoming, StreamError},
};
use futures_util::StreamExt;
use std::sync::{Arc, PoisonError, atomic::Ordering};
use tokio::sync::mpsc;

#[derive(Default)]
pub(super) struct Turn {
    pub stream: Option<String>,
    pub event_id: Option<String>,
    pub facts: RequestFacts,
    pub edits: Option<crate::rewrite::Context>,
    /// Only prepares the next turn. Free unless the provider reports work.
    pub warmup: bool,
    /// Known once the provider has started.
    native: Option<String>,
    timing: Timing,
    interrupted: bool,
    /// Another response is about to continue this one.
    continued: bool,
    report: Option<SocketUsage>,
    /// The unit of another connection that reported this work first.
    owner: Option<String>,
    /// None for a warm-up, or if another caller accounts for it.
    unit: Option<Unit>,
}

impl Turn {
    fn started(&self) -> bool {
        self.native.is_some() || self.timing.first_output_at_ms.is_some()
    }

    /// Not every upstream of a Responses connection repeats the stream ID.
    fn is_on(&self, stream: &Option<String>) -> bool {
        stream.is_none() || self.stream == *stream
    }

    fn refused(&mut self) -> Result<(), Error> {
        match self.unit.as_mut().and_then(|unit| unit.refused.take()) {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }

    /// Settlement starts now, whether or not the result is awaited.
    pub fn end(
        mut self,
        report: Option<SocketUsage>,
        outcome: Outcome,
        consumed: bool,
    ) -> impl Future<Output = ()> + Send {
        let (unit, usage) = report.or(self.report).map(|r| (r.unit, r.usage)).unzip();
        let mut usage = usage.unwrap_or_else(unmeasured);
        self.facts.model = self.facts.model.or(usage.request.model);
        usage.request = self.facts;
        let evidence = Evidence {
            unit,
            usage,
            timing: self.timing,
            outcome,
            consumed,
            reserve: self.continued,
            owner: self.owner,
        };
        let settled = self.unit.map(|unit| unit.end(evidence));
        async {
            if let Some(settled) = settled {
                settled.await;
            }
        }
    }
}

impl Context {
    /// Several connections can report on one Realtime or Live session. One for
    /// Responses only reports its own work, and some upstreams use an ID again.
    fn shared(&self, id: &Option<String>) -> Option<Native> {
        if self.target.operation.dialect() == Dialect::OpenAiResponses {
            return None;
        }
        id.clone().map(|id| ("response", id))
    }

    /// Some upstreams use a response ID again, so the latest one with it counts.
    async fn issue(&self, id: &str) -> Result<(), Error> {
        {
            let mut issued = self.issued.lock().unwrap_or_else(PoisonError::into_inner);
            issued.push_back(id.to_owned());
            if issued.len() > super::MAX_ISSUED {
                issued.pop_front();
            }
        }
        let resource = crate::Resource::Response(id.to_owned());
        if let Some(key) = resource_key(&self.caller.identity.namespace(), &resource) {
            let credential = self.target.credential_id.clone().into_bytes();
            let put = self.cache.put(&key, credential, self.ttl);
            put.await.map_err(unavailable)?;
        }
        Ok(())
    }

    pub fn turn(&self, unit: Option<Unit>) -> Turn {
        Turn {
            facts: RequestFacts {
                model: self.target.model.clone(),
                ..Default::default()
            },
            timing: Timing {
                sent_at_ms: Some(now_ms()),
                ..Default::default()
            },
            unit,
            ..Default::default()
        }
    }
}

pub(super) struct Download {
    context: Arc<Context>,
    upstream: Incoming<Frame>,
    signals: mpsc::Receiver<Signal>,
    /// None after the connection ended.
    meter: Option<SocketMeter>,
    /// In the order of their requests. Usually just one.
    turns: Vec<Turn>,
    session: Option<Turn>,
    helpers: Helpers,
    edited: Option<Frame>,
    /// Edits of the current frame if it belongs to no known turn. A turn that
    /// begins with this frame keeps them.
    fresh: Option<crate::rewrite::Context>,
}

impl Download {
    pub fn new(
        context: Arc<Context>,
        upstream: Incoming<Frame>,
        signals: mpsc::Receiver<Signal>,
        meter: SocketMeter,
        session: Option<Turn>,
    ) -> Self {
        Self {
            context,
            upstream,
            signals,
            meter: Some(meter),
            turns: Vec::new(),
            session,
            helpers: Helpers::default(),
            edited: None,
            fresh: None,
        }
    }

    pub async fn next(&mut self) -> Option<Result<Frame, StreamError>> {
        self.meter.as_ref()?;
        loop {
            // An admitted turn is known here before the provider can answer it.
            let item = tokio::select! {
                biased;
                Some(signal) = self.signals.recv() => match signal {
                    Signal::Turn(turn) => {
                        self.push(*turn);
                        continue;
                    }
                    Signal::Reply(frame) => Some(Ok(frame)),
                },
                item = self.upstream.next() => match item {
                    Some(Ok(frame)) => match self.observe(&frame).await {
                        Ok(()) => Some(Ok(self.edited.take().unwrap_or(frame))),
                        Err(error) => {
                            tracing::warn!(
                                connection = %self.context.connection_id, %error, "connection ended"
                            );
                            Some(Ok(close(&error)))
                        }
                    },
                    end => end,
                },
            };
            if !matches!(item, Some(Ok(Frame::Data(_)))) {
                self.finish();
            }
            return item;
        }
    }

    fn push(&mut self, turn: Turn) {
        // Gemini answers all input so far in one turn.
        if self.context.target.operation.dialect() == Dialect::Gemini
            && let Some(merged) = self.turns.pop_if(|turn| !turn.started())
        {
            drop(merged.end(None, Outcome::Cancelled, false));
        }
        self.turns.push(turn);
    }

    fn meter(&mut self, bytes: &[u8]) -> Option<SocketUsage> {
        self.meter.as_mut()?.observe(bytes)
    }

    /// The turn an event belongs to, or else the oldest request of its stream
    /// that still waits for an answer.
    fn find(&self, stream: &Option<String>, id: Option<&String>) -> Option<usize> {
        if self.context.target.operation.dialect() == Dialect::Gemini {
            return (!self.turns.is_empty()).then_some(0);
        }
        let same = |turn: &Turn| match id {
            Some(_) => turn.native.as_ref() == id,
            None => turn.native.is_some() && turn.is_on(stream),
        };
        let waiting = |turn: &Turn| !turn.started() && turn.is_on(stream);
        let running = self.turns.iter().position(same);
        running.or_else(|| self.turns.iter().position(waiting))
    }

    fn edit(&mut self, frame: &Frame, event: &Server<'_>) {
        let delegated = event.event.as_ref().and_then(|e| e.response.as_ref());
        let response = event.response.as_ref().or(delegated);
        let id = response
            .and_then(|r| r.id.as_ref())
            .or(event.response_id.as_ref());
        let edits = match self.find(&event.stream_id, id) {
            Some(i) => {
                self.fresh = None;
                &mut self.turns[i].edits
            }
            None => {
                self.fresh = self.context.begin_edits(None);
                &mut self.fresh
            }
        };
        if let Some(edits) = edits {
            let direction = crate::rewrite::Direction::Response;
            self.edited = super::edit_frame(frame, edits, direction, &Default::default());
        }
    }

    async fn observe(&mut self, frame: &Frame) -> Result<(), Error> {
        let Some(bytes) = payload(frame) else {
            return Ok(());
        };
        let Ok(mut event) = serde_json::from_slice::<Server>(bytes) else {
            return Ok(());
        };
        if !self.context.edits.is_empty() {
            self.edit(frame, &event);
        }
        if self.context.target.operation.dialect() == Dialect::Gemini {
            return self.live_turn(event, bytes).await;
        }
        if let Some(delegated) = event.event.take() {
            let helper = self.helpers.responses.clone();
            return match delegated.response {
                Some(response) => {
                    let (kind, stream) = (&*delegated.kind, event.stream_id);
                    self.response(kind, stream, response, helper, bytes).await
                }
                None => self.extra(bytes).await,
            };
        }
        if matches!(
            &*event.kind,
            "response.steer.pending" | "response.steer.failed"
        ) {
            // No response follows, or not before the client has acted.
            self.context.reserved().clear();
        }
        if answers_control(&event.kind) {
            self.answer_control();
            return Ok(());
        }
        match &*event.kind {
            "error" => self.reject(event).await,
            "conversation.item.input_audio_transcription.completed" => self.extra(bytes).await,
            kind if kind.starts_with("session.") && !kind.ends_with("delta") => {
                self.session(event.session, event.session_id, bytes).await;
                Ok(())
            }
            kind if kind.ends_with("delta") && !kind.contains(".input_") => {
                let turn = self.find(&event.stream_id, event.response_id.as_ref());
                let Some(i) = turn.filter(|i| self.turns[*i].native.is_some()) else {
                    return Ok(());
                };
                self.turns[i].timing.output(now_ms());
                self.charge(i).await?;
                self.turns[i].refused()
            }
            "response.output_item.done" => {
                self.meter(bytes);
                Ok(())
            }
            kind => match event.response {
                Some(response) => {
                    self.response(kind, event.stream_id, response, None, bytes)
                        .await
                }
                None => Ok(()),
            },
        }
    }

    async fn response(
        &mut self,
        kind: &str,
        stream: Option<String>,
        response: Response,
        helper: Option<String>,
        bytes: &[u8],
    ) -> Result<(), Error> {
        let ended = match kind {
            "response.created" | "response.in_progress" | "response.queued" => false,
            "response.completed"
            | "response.done"
            | "response.failed"
            | "response.incomplete"
            | "response.cancelled" => true,
            _ => return Ok(()),
        };
        if kind == "response.created" {
            self.meter(bytes);
        }
        // The meter ignores a response that has already ended.
        let report = if ended {
            let Some(report) = self.meter(bytes) else {
                return Ok(());
            };
            Some(report)
        } else {
            None
        };
        let steered = ended && response.is_steered();
        let i = self.locate(stream, response.id, helper).await?;
        if !ended {
            return self.turns[i].refused();
        }
        let consumed = |r: &SocketUsage| r.usage.quantities.values().any(|n| *n > 0);
        if report.as_ref().is_some_and(consumed) {
            self.charge(i).await?;
        }
        let mut turn = self.turns.remove(i);
        let refused = turn.refused();
        turn.continued = steered;
        // A control connection never sees the audio of a WebRTC call.
        let delivered = turn.timing.first_output_at_ms.is_some()
            || report.as_ref().is_some_and(|report| {
                let output = report.usage.quantities.get(&Metric::OutputTokens);
                output.is_some_and(|tokens| *tokens > 0)
            });
        let status = response.status.as_deref();
        let outcome = match status.unwrap_or(kind.trim_start_matches("response.")) {
            "completed" | "done" => Outcome::Succeeded,
            "incomplete" => Outcome::Partial,
            _ if delivered => Outcome::Partial,
            "failed" => Outcome::Failed,
            _ => Outcome::Cancelled,
        };
        turn.end(report, outcome, true).await;
        refused?;
        if self.context.target.operation.dialect() == Dialect::OpenAiResponses
            && let Some(response) = crate::engine::routing::Issued::from_event(bytes)
        {
            let context = &self.context;
            let (identity, credential) = (&context.caller.identity, &context.target.credential_id);
            response
                .hold(&*context.cache, identity, credential, context.ttl)
                .await?;
        }
        Ok(())
    }

    /// Find the turn of a response. The first event binds it to the oldest
    /// request of its stream, or else the provider started it by itself.
    async fn locate(
        &mut self,
        stream: Option<String>,
        id: Option<String>,
        helper: Option<String>,
    ) -> Result<usize, Error> {
        let found = self.find(&stream, id.as_ref());
        if let Some(i) = found
            && self.turns[i].native.is_some()
        {
            return Ok(i);
        }
        if let Some(id) = id.as_ref()
            && self.context.target.operation.dialect() == Dialect::OpenAiResponses
        {
            self.context.issue(id).await?;
        }
        if let Some(i) = found {
            let turn = &mut self.turns[i];
            if let (Some(unit), Some(native)) = (&turn.unit, self.context.shared(&id)) {
                turn.owner = self.context.identify(unit, native).await;
            }
            turn.native = id;
            return Ok(i);
        }
        let native = self.context.shared(&id);
        let mut turn = self.begin("primary", native, helper).await?;
        turn.stream = stream;
        turn.native = id;
        self.turns.push(turn);
        Ok(self.turns.len() - 1)
    }

    async fn begin(
        &mut self,
        purpose: &'static str,
        native: Option<Native>,
        helper: Option<String>,
    ) -> Result<Turn, Error> {
        let model = helper.filter(|model| self.context.own(model).is_none());
        let session = self.session.as_ref().and_then(|turn| turn.unit.as_ref());
        let open = Open {
            model: model.clone(),
            parent: session.map(|unit| unit.id.clone()),
            native,
            ..Open::started(purpose)
        };
        let mut turn = self.context.turn(self.context.open(open).await?);
        turn.edits = self.fresh.take();
        if model.is_some() {
            turn.facts.model = model;
        }
        Ok(turn)
    }

    /// Open a unit for a warm-up that the provider did not treat as one.
    async fn charge(&mut self, i: usize) -> Result<(), Error> {
        let turn = &self.turns[i];
        if !turn.warmup {
            return Ok(());
        }
        let native = self.context.shared(&turn.native);
        let model = turn.facts.model.clone();
        let unit = self.begin("warmup", native, model).await?.unit;
        let turn = &mut self.turns[i];
        (turn.unit, turn.warmup) = (unit, false);
        Ok(())
    }

    /// False if no control event waits for an answer.
    fn answer_control(&self) -> bool {
        let one_less = |n: usize| n.checked_sub(1);
        let controls = &self.context.controls;
        controls
            .try_update(Ordering::AcqRel, Ordering::Acquire, one_less)
            .is_ok()
    }

    /// Only the provider's own answer to a request proves that it did nothing.
    async fn reject(&mut self, event: Server<'_>) -> Result<(), Error> {
        let Some(error) = event.error else {
            return Ok(());
        };
        let operation = self.context.target.operation.kind();
        let busy = error
            .code
            .as_deref()
            .is_some_and(|code| code.contains("active_response") || code == "response_in_progress");
        let rejected = self.turns.iter().position(|turn| {
            !turn.started()
                && turn.is_on(&event.stream_id)
                && match &error.event_id {
                    Some(id) => turn.event_id.as_ref() == Some(id),
                    // Other events of a Realtime session can fail as well.
                    None => busy || operation == OperationKind::GenerateContent,
                }
        });
        if let Some(i) = rejected {
            let turn = self.turns.remove(i);
            turn.end(None, Outcome::Failed, false).await;
        } else if self.context.target.operation.dialect() == Dialect::OpenAiResponses
            && !self.answer_control()
            && let Some(i) = self.find(&event.stream_id, None)
        {
            // The error took the place of the last event of this response.
            let turn = self.turns.remove(i);
            let outcome = match turn.timing.first_output_at_ms {
                Some(_) => Outcome::Partial,
                None => Outcome::Failed,
            };
            turn.end(None, outcome, true).await;
        }
        if self.turns.is_empty() {
            self.context.reserved().clear();
        }
        Ok(())
    }

    async fn session(&mut self, session: Option<Session>, id: Option<String>, bytes: &[u8]) {
        let id = id.or_else(|| session.as_ref()?.id.clone());
        if let Some(session) = session {
            self.helpers = session.helpers();
        }
        if let (Some(turn), Some(id)) = (&mut self.session, id)
            && turn.native.is_none()
            && let Some(unit) = &turn.unit
        {
            // A reconnect continues the clock of the same session.
            turn.owner = self.context.identify(unit, ("session", id.clone())).await;
            turn.native = Some(id);
        }
        if let Some(report) = self.meter(bytes)
            && let Some(turn) = self.session.take()
        {
            turn.end(Some(report), Outcome::Succeeded, true).await;
        }
    }

    /// Helper work that is only reported once it is complete.
    async fn extra(&mut self, bytes: &[u8]) -> Result<(), Error> {
        let Some(report) = self.meter(bytes) else {
            return Ok(());
        };
        let (purpose, id, helper) = match &report.unit {
            SocketUnit::Transcription {
                item_id,
                content_index,
            } => (
                "transcription",
                format!("{item_id}/{content_index}"),
                &self.helpers.transcription,
            ),
            SocketUnit::Decision { id } => ("decision", id.clone(), &self.helpers.decisions),
            _ => return Ok(()),
        };
        let native = Some((purpose, id));
        let mut turn = self.begin(purpose, native, helper.clone()).await?;
        let refused = turn.refused();
        turn.end(Some(report), Outcome::Succeeded, true).await;
        refused
    }

    async fn live_turn(&mut self, event: Server<'_>, bytes: &[u8]) -> Result<(), Error> {
        let content = event.server_content.unwrap_or_default();
        let output = content.model_turn.is_some()
            || content.output_transcription.is_some()
            || event.tool_call.is_some();
        let interrupted = content.interrupted == Some(true);
        let complete = content.turn_complete == Some(true);
        let report = if event.usage_metadata.is_some() || interrupted || complete {
            self.meter(bytes)
        } else {
            None
        };
        if self.turns.is_empty() && (output || report.is_some()) {
            let turn = self.begin("primary", None, None).await?;
            self.turns.push(turn);
        }
        let Some(turn) = self.turns.first_mut() else {
            return Ok(());
        };
        if output {
            turn.timing.output(now_ms());
        }
        turn.interrupted |= interrupted;
        // The usage of an interrupted turn can follow with its end.
        if let Some(report) = report
            && (turn.report.is_none() || !report.usage.quantities.is_empty())
        {
            turn.report = Some(report);
        }
        let refused = turn.refused();
        if complete {
            let turn = self.turns.remove(0);
            let outcome = if turn.interrupted {
                Outcome::Partial
            } else {
                Outcome::Succeeded
            };
            turn.end(None, outcome, true).await;
        }
        refused
    }

    /// Hand over what is known about open units. Incomplete ones stay on the
    /// ledger until another connection or the recovery resolves them.
    fn finish(&mut self) {
        let Some(meter) = self.meter.take() else {
            return;
        };
        self.signals.close();
        while let Ok(signal) = self.signals.try_recv() {
            if let Signal::Turn(turn) = signal {
                self.turns.push(*turn);
            }
        }
        meter.finish(|mut report| {
            let turn = match report.unit {
                SocketUnit::Session { .. } => {
                    // The clock is a total so far, and a reconnect replaces it.
                    // Left open, it would block the budget for that reconnect.
                    if !report.usage.quantities.is_empty() {
                        report.usage.completeness = Completeness::Complete;
                    }
                    self.session.as_mut()
                }
                SocketUnit::Turn { .. } => self.turns.first_mut(),
                _ => None,
            };
            if let Some(turn) = turn
                && (turn.report.is_none() || !report.usage.quantities.is_empty())
            {
                turn.report = Some(report);
            }
        });
        for turn in self.session.take().into_iter().chain(self.turns.drain(..)) {
            let measured = turn
                .report
                .as_ref()
                .is_some_and(|report| !report.usage.quantities.is_empty());
            let outcome = if measured || turn.timing.first_output_at_ms.is_some() {
                Outcome::Partial
            } else {
                Outcome::Cancelled
            };
            drop(turn.end(None, outcome, true));
        }
    }
}

impl Drop for Download {
    fn drop(&mut self) {
        self.finish();
    }
}
