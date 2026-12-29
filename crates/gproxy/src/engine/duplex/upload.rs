//! The client half. No event that names another model or starts a turn is
//! forwarded before it was authorized.
use super::{
    Context, Signal, Turn, reconnect,
    unit::Open,
    wire::{Client, MODELS, payload, refusal},
};
use crate::{
    Error, StateError,
    api::invalid,
    billing::policy::Candidate,
    engine::execution::strip_thinking,
    protocol::{Dialect, OperationKind},
    store::ledger::Outcome,
    transport::{Frame, Message, StreamError},
};
use serde_json::Value;
use std::sync::{Arc, atomic::Ordering};

/// None if the event was refused. The answer goes through the other half.
pub(super) async fn forward(
    context: Arc<Context>,
    mut frame: Frame,
) -> Result<Option<Frame>, StreamError> {
    if context.signals.is_closed() {
        return Err(StreamError::Cancelled);
    }
    if context.expired() {
        context
            .signals
            .send(Signal::Reply(super::reconnect()))
            .await
            .map_err(|_| StreamError::Cancelled)?;
        return Ok(None);
    }
    let edits = context.begin_edits(Some(&mut frame));
    if context.strip_thinking
        && let Some(body) =
            payload(&frame).and_then(|bytes| strip_thinking(context.target.operation, bytes))
    {
        frame = replaced(&frame, body.to_string());
    }
    let Some(bytes) = payload(&frame) else {
        return Ok(Some(frame));
    };
    let (event, result) = match serde_json::from_slice::<Client>(bytes) {
        Ok(event) => {
            let result = context.authorize(&event, bytes).await;
            (event, result)
        }
        Err(_) => (
            Client::default(),
            Err(invalid("event", "not a valid event")),
        ),
    };
    let result = match result {
        Ok((Some(mut turn), alias)) => {
            turn.edits = edits;
            context.announce(turn).await.map(|()| alias)
        }
        other => other.map(|(_, alias)| alias),
    };
    match result {
        Ok(alias) => {
            if context.target.operation.dialect() == Dialect::OpenAiResponses
                && event.kind != "response.create"
            {
                context.controls.fetch_add(1, Ordering::AcqRel);
            }
            Ok(Some(if alias { context.resolve(frame) } else { frame }))
        }
        Err(error) => {
            if let Error::Accounting(error) = &error {
                tracing::warn!(connection = %context.connection_id, %error, "turn not admitted");
            }
            let reply = if context.expired() {
                reconnect()
            } else {
                refusal(context.target.operation, &event, &error)
            };
            let sent = context.signals.send(Signal::Reply(reply)).await;
            sent.map(|()| None).map_err(|_| StreamError::Cancelled)
        }
    }
}

impl Context {
    /// Let the other half know the turn before the provider can answer it.
    async fn announce(&self, turn: Box<Turn>) -> Result<(), Error> {
        let error = match self.signals.reserve().await {
            Ok(slot) if !self.retired() => {
                slot.send(Signal::Turn(turn));
                return Ok(());
            }
            Ok(_) => Error::Unavailable,
            Err(_) => Error::Cancelled,
        };
        turn.end(None, Outcome::Cancelled, false).await;
        Err(error)
    }

    /// Returns the admitted turn, and whether a model alias has to be resolved.
    async fn authorize(
        self: &Arc<Self>,
        event: &Client<'_>,
        bytes: &[u8],
    ) -> Result<(Option<Box<Turn>>, bool), Error> {
        // Both add input, so the provider goes on working for this caller.
        if matches!(&*event.kind, "response.steer" | "response.inject") {
            self.verify().await?;
        }
        if let Some(id) = &event.previous_response_id
            && !self.issued(id)
        {
            let bound = crate::engine::routing::bound(
                &*self.cache,
                &self.caller.identity,
                &crate::Resource::Response(id.clone()),
            )
            .await?;
            // The client can then send its whole input instead.
            if bound.as_deref() != Some(self.target.credential_id.as_str()) {
                return Err(Error::State(StateError::Missing));
            }
        }
        // Buffered media has other events. Realtime items never leave their session.
        if self.target.operation.dialect() == Dialect::OpenAiResponses
            && event.kind.starts_with("response.")
        {
            let mut held = crate::engine::routing::references(bytes)?;
            crate::engine::execution::responses_files(bytes, &mut held)?;
            crate::engine::routing::verify(
                &*self.cache,
                &self.caller.identity,
                &held,
                &self.target.credential_id,
            )
            .await?;
        }
        let mut alias = false;
        for model in event.models() {
            alias |= match self.own(model) {
                Some(alias) => alias,
                None if self.target.model.is_some() => return Err(Error::Forbidden),
                None => self.permit(model).map(|()| false)?,
            };
        }
        for model in event.session.iter().flat_map(|s| s.helper_models()) {
            alias |= match self.own(model) {
                Some(alias) => alias,
                None => self.permit(model).map(|()| false)?,
            };
        }
        if !event.starts_turn() {
            return Ok((None, alias));
        }
        // A stored prompt could otherwise select its own model.
        if self.target.operation.kind() == OperationKind::GenerateContent && event.model.is_none() {
            return Err(invalid("model", "required"));
        }
        let warmup = event.generate == Some(false)
            && self.target.operation.kind() == OperationKind::GenerateContent;
        let mut turn = if warmup {
            self.verify().await?;
            self.turn(None)
        } else {
            let mut open = Open::new("primary");
            if self.target.model.is_none() {
                open.model.clone_from(&event.model);
            }
            self.turn(self.open(open).await?)
        };
        turn.warmup = warmup;
        if turn.facts.model.is_none() {
            turn.facts.model.clone_from(&event.model);
        }
        turn.stream.clone_from(&event.stream_id);
        turn.event_id.clone_from(&event.event_id);
        turn.facts.service_tier.clone_from(&event.service_tier);
        Ok((Some(Box::new(turn)), alias))
    }

    fn bare<'a>(&self, model: &'a str) -> &'a str {
        match self.target.operation.dialect() {
            Dialect::Gemini => model.strip_prefix("models/").unwrap_or(model),
            _ => model,
        }
    }

    /// None for another model, true for an alias of the connection's own one.
    pub(super) fn own(&self, model: &str) -> Option<bool> {
        let same = |own: &Option<String>| {
            own.as_ref()
                .is_some_and(|own| self.bare(own) == self.bare(model))
        };
        if same(&self.target.model) {
            Some(false)
        } else {
            let short = self.mount.as_ref().zip(self.product.as_deref());
            let short = short.map(|(mount, product)| mount.short(product));
            (same(&self.product) || short == Some(self.bare(model)))
                .then_some(self.target.model.is_some())
        }
    }

    /// A helper model is a product of its own, served by the same provider.
    fn permit(&self, model: &str) -> Result<(), Error> {
        let caller = self
            .accounting
            .caller(&self.caller, self.grant.as_ref())
            .map_err(Error::Accounting)?;
        let request = caller
            .request(self.target.operation.kind().as_str(), Some(model))
            .map_err(|_| Error::Forbidden)?;
        let candidate = Candidate {
            provider: &self.target.provider,
            channel: &self.channel,
            upstream_model: Some(model),
        };
        request
            .authorize(candidate)
            .map(|_| ())
            .map_err(|_| Error::Forbidden)
    }

    fn resolve(&self, frame: Frame) -> Frame {
        let edited = payload(&frame).and_then(|bytes| {
            let native = self.target.model.as_deref()?;
            let mut event: Value = serde_json::from_slice(bytes).ok()?;
            for path in MODELS {
                if let Some(Value::String(model)) = event.pointer_mut(path)
                    && self.own(model) == Some(true)
                {
                    let prefix = &model[..model.len() - self.bare(model).len()];
                    *model = format!("{prefix}{}", self.bare(native));
                }
            }
            Some(event.to_string())
        });
        match edited {
            Some(text) => replaced(&frame, text),
            None => frame,
        }
    }
}

/// The new content in the kind of message that the client sent.
fn replaced(frame: &Frame, text: String) -> Frame {
    Frame::Data(match frame {
        Frame::Data(Message::Binary(_)) => Message::Binary(text.into()),
        _ => Message::Text(text),
    })
}
