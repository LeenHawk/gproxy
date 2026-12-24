use super::{
    Runtime, Session,
    background::Job,
    control, conversation, exchange,
    history::{Archive, Local, Slot, Thread},
    interaction, managed, new_id, now_ms,
    records::Records,
    session::Verified,
};
use crate::{
    Call, Connect, Connection, Error, Reply, Resource, Route,
    billing::policy::Applicable,
    channel::{Failure, Target},
    convert::{
        self, Converter,
        state::{Replay, Turn, issued_at},
    },
    engine::{
        Capture, Path,
        access::Access,
        accounting::{self, Authorized, CostEvidence, Dispatch, Work},
        duplex::Duplex,
        events, limits,
        routing::{self, Choice, Selection},
        settlement::{Logical, Physical},
    },
    observability::{Action as Event, ErrorKind, Stage},
    protocol::{Dialect, Operation, OperationKind, Transport},
    rewrite::{self, Direction, Unit},
    scheduler::{
        Action, CandidateId, Trigger,
        policy::{Capacity, Fallback, Policy},
    },
    store::{
        Store,
        ledger::Side,
        supply::{self, Supply},
    },
    transport::{Body, Handshake, Request, Response},
};
use http::{Method, StatusCode};
use std::{
    collections::HashSet,
    sync::atomic::Ordering,
    time::{Duration, Instant},
};
use tokio::time::sleep_until;

mod candidates;

/// State needed to send on the selected target. It carries no scheduler.
struct DispatchScope<'a> {
    session: &'a Session,
    verified: &'a Verified,
    route: &'a Route,
    access: &'a Access<'a>,
    rules: Applicable<'a, 'a>,
    streaming: bool,
    id: String,
    started: i64,
    capture: Option<Capture>,
}

struct HttpInput {
    call: Call,
    connection: Option<(Local, Slot)>,
    verified: Verified,
    metadata: Metadata,
    continuation: interaction::Continuation,
    deadline: Instant,
}

#[derive(Default)]
struct History {
    conversation: Option<conversation::Turn>,
    continuation: interaction::Continuation,
}

struct Run<'a> {
    scope: DispatchScope<'a>,
    thread: Option<&'a Thread>,
    policy: &'a Policy,
    plan: routing::Plan<'a>,
    deadline: Instant,
}

impl<'a> std::ops::Deref for Run<'a> {
    type Target = DispatchScope<'a>;
    fn deref(&self) -> &Self::Target {
        &self.scope
    }
}

impl Session {
    async fn plan<'a>(
        &'a self,
        route: &'a Route,
        verified: &'a Verified,
        access: &'a Access<'a>,
        thread: Option<&'a Thread>,
        streaming: bool,
        deadline: Instant,
    ) -> Result<Run<'a>, Error> {
        let rt = &self.runtime;
        super::resources::check(route)?;
        let policy = match access.strategy() {
            Some(s) => rt.config.strategies.get(s.plan).ok_or(Error::Unavailable)?,
            None => &rt.config.default,
        };
        let socket = route.operation.transport() == Transport::WebSocket;
        // A conversion cannot send what only the upstream remembers.
        let pinned = route.resources.iter().any(|resource| {
            matches!(
                resource,
                Resource::Response(_)
                    | Resource::Conversation(_)
                    | Resource::Item(_)
                    | Resource::Interaction(_)
            )
        });
        let id = new_id();
        let started = now_ms();
        let plan = rt
            .router
            .plan(route, access, rt.cache.as_ref(), |target| {
                let endpoint = rt.providers.get(&target.provider)?;
                let sockets = endpoint.supports_socket();
                if socket && !sockets {
                    return None;
                }
                let supported = endpoint.operations(target.model.as_deref());
                if supported.contains(&target.operation) {
                    return Some(Path::Native);
                }
                let converter = Converter::fallback(target.operation, supported, sockets)?;
                if pinned && !converter.same_protocol_socket() {
                    return None;
                }
                Some(Path::Convert(converter))
            })
            .await?;
        let capture = rt.capture(&verified.caller.identity, route, &id, None);
        Ok(Run {
            scope: DispatchScope {
                session: self,
                verified,
                route,
                access,
                rules: access.rules(),
                streaming,
                id,
                started,
                capture,
            },
            thread,
            policy,
            plan,
            deadline,
        })
    }

    /// A connection passes what it keeps itself, see [`Local`].
    pub(super) async fn http(
        &self,
        call: Call,
        deadline: Instant,
        connection: Option<(Local, Slot)>,
    ) -> Result<Reply, Error> {
        let Call {
            mut route,
            mut request,
        } = call;
        if route.operation.transport() != Transport::Http {
            return Err(Error::NoTarget);
        }
        let rt = &self.runtime;
        let verified = tokio::time::timeout_at(deadline.into(), self.entrance.verify(&rt.store))
            .await
            .map_err(|_| Error::Limit)??;
        exchange::sanitize(&mut request);
        // Responses continuation, retention and references must be known before the
        // first attempt. Only buffer streamed JSON here, never uploads or native media.
        let kind = route.operation.kind();
        if (route.operation.dialect() == Dialect::OpenAiResponses
            && matches!(
                kind,
                OperationKind::CreateConversation
                    | OperationKind::CountTokens
                    | OperationKind::CompactContent
                    | OperationKind::GenerateContent
            ))
            || matches!(
                kind,
                OperationKind::CreateInteraction | OperationKind::CreateSpeech
            )
        {
            if super::super::upstream::format(&request.headers)
                != crate::engine::metering::Format::Json
            {
                return Err(exchange::invalid(
                    "body",
                    "expected an uncompressed JSON request",
                ));
            }
            if matches!(request.body, Body::Stream(_)) {
                tokio::time::timeout_at(
                    deadline.into(),
                    exchange::buffer(&mut request, rt.config.document_limit),
                )
                .await
                .map_err(|_| Error::Limit)??;
            }
            // Only a conversation can be created without any fields.
            let optional = route.operation.kind() == OperationKind::CreateConversation;
            if !matches!(&request.body,Body::Complete(b) if b.iter().find(|b|!b.is_ascii_whitespace())==Some(&b'{') || optional && b.is_empty())
            {
                return Err(exchange::invalid("body", "expected a JSON object"));
            }
        }
        let continuation = if kind == OperationKind::CreateInteraction {
            let records = Records::new(rt, &verified.caller.identity);
            tokio::time::timeout_at(
                deadline.into(),
                interaction::expand(&records, &mut request, &mut route),
            )
            .await
            .map_err(|_| Error::Limit)??
        } else {
            Default::default()
        };
        let metadata = Metadata::read(&request, route.model.as_deref(), kind)?;
        let background = metadata.background
            && (kind == OperationKind::CreateInteraction || route.operation == super::bridge::HTTP);
        let input = HttpInput {
            call: Call { route, request },
            metadata,
            connection,
            verified,
            continuation,
            deadline,
        };
        if !background {
            return self.serve(input, None).await;
        }
        let session = self.clone();
        let (notify, reply) = tokio::sync::oneshot::channel();
        let mut job = Job::new(
            Records::new(rt, &input.verified.caller.identity),
            kind == OperationKind::CreateInteraction,
            input.metadata.streaming,
            deadline,
            notify,
        );
        tokio::spawn(async move {
            let result = session.serve(input, Some(&mut job)).await;
            match job.finish(result).await {
                Ok(()) | Err(Error::State(crate::convert::state::StateError::Conflict)) => {}
                Err(error) => tracing::error!(?error, "failed to publish background result"),
            }
        });
        reply.await.map_err(|_| Error::Unavailable)?
    }

    async fn serve(&self, input: HttpInput, job: Option<&mut Job>) -> Result<Reply, Error> {
        let HttpInput {
            call: Call {
                mut route,
                mut request,
            },
            connection,
            verified,
            metadata: input,
            continuation,
            deadline,
        } = input;
        let rt = &self.runtime;
        let kind = route.operation.kind();
        let caller = rt
            .accounting
            .caller(&verified.caller, verified.grant.as_ref())
            .map_err(Error::Accounting)?;
        let access = Access::new(
            &caller,
            route.operation.kind().as_str(),
            route.model.as_deref(),
        )
        .map_err(|_| Error::Forbidden)?;
        let may_reference = managed::accepts(route.operation);
        if may_reference
            && matches!(request.body, Body::Stream(_))
            && super::super::upstream::format(&request.headers)
                == crate::engine::metering::Format::Json
        {
            tokio::time::timeout_at(
                deadline.into(),
                exchange::buffer(&mut request, rt.config.document_limit),
            )
            .await
            .map_err(|_| Error::Limit)??;
        }
        if kind == OperationKind::CreateConversationItems {
            managed::Files::constrain(route.operation, &request, &mut route.resources)?;
        }
        if let Some(local) = control::path(kind, &request, &mut route.resources)? {
            return tokio::time::timeout_at(
                deadline.into(),
                self.manage(local, &route, request, &verified, &access),
            )
            .await
            .map_err(|_| Error::Limit)?;
        }
        let (mut opening, mut finalizing) = (None, None);
        if super::upload::is_resumable(&route, &request) {
            let step = super::upload::receive(
                rt,
                &verified.caller.identity,
                &mut route.resources,
                &mut request,
            );
            match tokio::time::timeout_at(deadline.into(), step)
                .await
                .map_err(|_| Error::Limit)??
            {
                super::upload::Step::Reply(reply) => return Ok(reply),
                super::upload::Step::Start(start) => opening = Some(start),
                super::upload::Step::Finalize(finalize) => finalizing = Some(finalize),
            }
        }
        if let Some(resource) = input.resource
            && !route.resources.contains(&resource)
        {
            route.resources.push(resource);
        }
        let owner = &verified.caller.identity;
        let mut history = History {
            continuation,
            conversation: None,
        };
        if route.operation.dialect() == Dialect::OpenAiResponses
            && matches!(
                kind,
                OperationKind::GenerateContent
                    | OperationKind::CountTokens
                    | OperationKind::CompactContent
            )
        {
            history.conversation = tokio::time::timeout_at(
                deadline.into(),
                conversation::expand(Records::new(rt, owner), &mut request, &mut route.resources),
            )
            .await
            .map_err(|_| Error::Limit)??;
        }
        // Prefer the holder's native ID. Expand a retained copy only if
        // no eligible target can use every reference as it stands.
        if may_reference && kind != OperationKind::CreateConversationItems {
            managed::Files::constrain(route.operation, &request, &mut route.resources)?;
        }
        if matches!(
            kind,
            OperationKind::RetrieveFile
                | OperationKind::DeleteFile
                | OperationKind::RetrieveFileContent
        ) {
            let id = crate::convert::media::file_path(&request.path)?;
            route.resources.retain(|r| !matches!(r, Resource::File(_)));
            route.resources.push(Resource::File(id.clone()));
            if kind == OperationKind::RetrieveFileContent {
                let target = self.local_target(&route, &access).await?;
                let files = managed::Files::new(rt, owner);
                if let Some(response) =
                    tokio::time::timeout_at(deadline.into(), files.download(&id))
                        .await
                        .map_err(|_| Error::Limit)??
                {
                    return Ok(Reply { target, response });
                }
            }
        }
        let mut thread = None;
        if route.operation.dialect() == Dialect::OpenAiResponses
            && matches!(
                kind,
                OperationKind::GenerateContent
                    | OperationKind::CompactContent
                    | OperationKind::CountTokens
                    | OperationKind::CreateConversation
            )
        {
            let (local, slot) = connection.unzip();
            let previous = input.previous_response_id;
            let Body::Complete(bytes) = &request.body else {
                return Err(Error::Unavailable);
            };
            let held = routing::references(bytes)?;
            let opened = Thread::open(
                self.archive(&verified, local),
                previous.as_deref(),
                input.store != Some(false),
                // Only the upstream can continue a turn that refers to its items.
                route.operation.kind() == OperationKind::GenerateContent && held.is_empty(),
                slot.unwrap_or_default(),
            );
            let opened = tokio::time::timeout_at(deadline.into(), opened)
                .await
                .map_err(|_| Error::Limit)??;
            route
                .resources
                .retain(|r| !matches!(r, Resource::Response(id) if issued_at(id).is_some()));
            if opened.pinned() {
                route.resources.extend(previous.map(Resource::Response));
            }
            route.resources.extend(held);
            thread = Some(opened);
        }
        let plan = tokio::time::timeout_at(
            deadline.into(),
            self.plan(
                &route,
                &verified,
                &access,
                thread.as_ref(),
                input.streaming,
                deadline,
            ),
        )
        .await
        .map_err(|_| Error::Limit)?;
        let mut expanded;
        let mut run = match plan {
            Err(Error::NoTarget | Error::Forbidden)
                if kind == OperationKind::CreateConversation
                    && route
                        .resources
                        .iter()
                        .all(|r| matches!(r, Resource::File(_))) =>
            {
                let target = self.local_target(&route, &access).await?;
                let response = conversation::create(Records::new(rt, owner), request).await?;
                return Ok(Reply { target, response });
            }

            Err(Error::NoTarget | Error::Forbidden)
                if may_reference
                    && route
                        .resources
                        .iter()
                        .any(|r| matches!(r, Resource::File(_))) =>
            {
                expanded = route.clone();
                let files = managed::Files::new(rt, owner);
                tokio::time::timeout_at(
                    deadline.into(),
                    files.expand(route.operation, &mut request, &mut expanded.resources),
                )
                .await
                .map_err(|_| Error::Limit)??;
                tokio::time::timeout_at(
                    deadline.into(),
                    self.plan(
                        &expanded,
                        &verified,
                        &access,
                        thread.as_ref(),
                        input.streaming,
                        deadline,
                    ),
                )
                .await
                .map_err(|_| Error::Limit)??
            }
            other => other?,
        };
        if let Some(log) = &run.capture {
            log.request("", &mut request);
        }
        let mut logical = Logical::new(rt.store.clone(), rt.accounting.clone());
        let result = if let Some(start) = opening {
            let open = async {
                let (id, _) = run.choose(&mut run.decisions()).await?;
                let target = run.plan.get(id).ok_or(Error::NoTarget)?.target.clone();
                start.open(rt, &verified.caller.identity, target).await
            };
            tokio::time::timeout_at(deadline.into(), open)
                .await
                .unwrap_or(Err(Error::Limit))
        } else {
            let execute = async {
                if let Some(finalize) = &mut finalizing {
                    finalize.claim().await?;
                }
                run.execute(request, &mut logical, &history, job).await
            };
            let executed = tokio::time::timeout_at(deadline.into(), execute)
                .await
                .unwrap_or(Err(Error::Limit));
            let sent = logical.call().is_some();
            let result = match executed {
                Ok((target, None, response)) => logical
                    .deliver_group(response, rt.config.stream_idle)
                    .await
                    .map(|response| Reply { target, response }),
                Ok((target, Some(physical), response)) => physical
                    .respond(logical, response, rt.config.stream_idle)
                    .await
                    .map(|response| Reply { target, response }),
                Err(Error::Cancelled) => logical
                    .abort(crate::store::ledger::Outcome::Cancelled)
                    .await
                    .and(Err(Error::Cancelled)),
                Err(e) => logical.fail().await.and(Err(e)),
            };
            match finalizing {
                Some(finalize) => finalize.conclude(rt, result, sent).await,
                None => result,
            }
        };
        if let Some(log) = run.scope.capture.take() {
            match result {
                Ok(mut reply) => {
                    log.response(&mut reply.response);
                    return Ok(reply);
                }
                Err(e) => {
                    record_failure(log, &e);
                    return Err(e);
                }
            }
        }
        result
    }

    pub(super) async fn open(
        &self,
        connect: Connect,
        deadline: Instant,
    ) -> Result<Connection, Error> {
        let Connect {
            route,
            mut handshake,
        } = connect;
        if route.operation.transport() != Transport::WebSocket {
            return Err(Error::NoTarget);
        }
        let verified = self.entrance.verify(&self.runtime.store).await?;
        let caller = self
            .runtime
            .accounting
            .caller(&verified.caller, verified.grant.as_ref())
            .map_err(Error::Accounting)?;
        let access = Access::new(
            &caller,
            route.operation.kind().as_str(),
            route.model.as_deref(),
        )
        .map_err(|_| Error::Forbidden)?;
        exchange::sanitize(&mut handshake);
        if route.operation.kind() == OperationKind::ConnectRealtime {
            // Browser clients can put a credential alongside the protocol.
            // Keep only the recognized protocol before capture and dispatch.
            use http::header::{HeaderValue, SEC_WEBSOCKET_PROTOCOL};
            let offered = handshake
                .headers
                .get_all(SEC_WEBSOCKET_PROTOCOL)
                .iter()
                .filter_map(|h| h.to_str().ok())
                .flat_map(|h| h.split(','))
                .any(|name| name.trim() == "realtime");
            handshake.headers.remove(SEC_WEBSOCKET_PROTOCOL);
            if offered {
                handshake
                    .headers
                    .insert(SEC_WEBSOCKET_PROTOCOL, HeaderValue::from_static("realtime"));
            }
        }
        let mut run = self
            .plan(&route, &verified, &access, None, true, deadline)
            .await?;
        if let Some(log) = &run.capture {
            log.socket_dialect(route.operation.dialect());
            log.request_head("", &handshake);
        }
        let mut connection = match run.connect(handshake).await {
            Ok(connection) => connection,
            Err(e) => {
                if let Some(log) = run.scope.capture.take() {
                    record_failure(log, &e);
                }
                return Err(e);
            }
        };
        if let Some(log) = run.scope.capture.take() {
            log.response_head(&Response {
                status: StatusCode::SWITCHING_PROTOCOLS,
                headers: Default::default(),
                body: (),
            });
            connection.socket = log.socket(connection.socket);
        }
        Ok(connection)
    }
}

impl Session {
    pub(super) fn archive(&self, verified: &Verified, local: Option<Local>) -> Archive {
        let rt = &self.runtime;
        Archive {
            records: Records::new(rt, &verified.caller.identity),
            local,
        }
    }

    /// Whether some target can serve the route, without sending anything.
    pub(super) async fn check(&self, route: &Route, deadline: Instant) -> Result<Verified, Error> {
        let rt = &self.runtime;
        let verified = self.entrance.verify(&rt.store).await?;
        {
            let caller = rt
                .accounting
                .caller(&verified.caller, verified.grant.as_ref())
                .map_err(Error::Accounting)?;
            let access = Access::new(
                &caller,
                route.operation.kind().as_str(),
                route.model.as_deref(),
            )
            .map_err(|_| Error::Forbidden)?;
            self.plan(route, &verified, &access, None, true, deadline)
                .await?;
        }
        Ok(verified)
    }
}

/// The few fields that matter before a target is known. Streamed bodies stay opaque.
#[derive(Default)]
struct Metadata {
    background: bool,
    streaming: bool,
    store: Option<bool>,
    previous_response_id: Option<String>,
    resource: Option<Resource>,
}

impl Metadata {
    fn read(request: &Request, product: Option<&str>, kind: OperationKind) -> Result<Self, Error> {
        #[derive(serde::Deserialize)]
        struct Fields<'a> {
            #[serde(borrow)]
            model: Option<std::borrow::Cow<'a, str>>,
            stream: Option<bool>,
            #[serde(borrow)]
            background: Option<&'a serde_json::value::RawValue>,
            store: Option<bool>,
            previous_response_id: Option<String>,
        }
        #[derive(serde::Deserialize)]
        struct Interaction {
            model: Option<String>,
            agent: Option<String>,
            previous_interaction_id: Option<String>,
            stream: Option<bool>,
            background: Option<bool>,
        }
        let events = || {
            request.path.ends_with(":streamGenerateContent")
                || request
                    .headers
                    .get(http::header::ACCEPT)
                    .is_some_and(|v| v.as_bytes().windows(17).any(|w| w == b"text/event-stream"))
        };
        if let Body::Complete(bytes) = &request.body
            && bytes.iter().find(|b| !b.is_ascii_whitespace()) == Some(&b'{')
            && super::super::upstream::format(&request.headers)
                == crate::engine::metering::Format::Json
        {
            if kind == OperationKind::CreateSpeech {
                use crate::protocol::openai::audio::{SpeechStreamFormat, SpeechVoice};
                #[derive(serde::Deserialize)]
                struct Speech {
                    model: Option<String>,
                    voice: SpeechVoice,
                    stream_format: Option<SpeechStreamFormat>,
                }
                let speech: Speech = serde_json::from_slice(bytes)
                    .map_err(|_| exchange::invalid("body", "invalid speech metadata"))?;
                if speech.model.is_some() && speech.model.as_deref() != product {
                    return Err(Error::Forbidden);
                }
                return Ok(Self {
                    streaming: speech.stream_format == Some(SpeechStreamFormat::Sse),
                    resource: match speech.voice {
                        SpeechVoice::Custom(voice) => Some(Resource::Voice(voice.id)),
                        SpeechVoice::Name(_) => None,
                    },
                    ..Self::default()
                });
            }
            if kind == OperationKind::CreateInteraction {
                let f: Interaction = serde_json::from_slice(bytes)
                    .map_err(|_| exchange::invalid("body", "invalid interaction metadata"))?;
                let model = match (&f.model, &f.agent) {
                    (Some(name), None) | (None, Some(name)) => Some(name.as_str()),
                    (None, None) if f.previous_interaction_id.is_some() => None,
                    _ => return Err(exchange::invalid("model", "expected one model or agent")),
                };
                if model.is_some() && model != product {
                    return Err(Error::Forbidden);
                }
                let stream = request
                    .query
                    .as_deref()
                    .and_then(|q| form_urlencoded::parse(q.as_bytes()).find(|(k, _)| k == "stream"))
                    .map(|(_, v)| v == "true");
                return Ok(Self {
                    streaming: f.stream.or(stream).unwrap_or_else(events),
                    background: f.background.unwrap_or(false),
                    resource: f.previous_interaction_id.map(Resource::Interaction),
                    ..Self::default()
                });
            }
            let fields = serde_json::from_slice::<Fields>(bytes)
                .map_err(|_| exchange::invalid("body", "invalid request metadata"))?;
            if fields.model.is_some() && fields.model.as_deref() != product {
                return Err(Error::Forbidden);
            }
            return Ok(Self {
                streaming: fields.stream.unwrap_or_else(events),
                background: fields.background.is_some_and(|v| v.get() == "true"),
                store: fields.store,
                previous_response_id: fields.previous_response_id,
                resource: None,
            });
        }
        Ok(Self {
            streaming: events(),
            ..Self::default()
        })
    }
}

fn record_failure(log: Capture, e: &Error) {
    let (stage, reason) = match e {
        Error::Conversion(_) | Error::Reply(_) => (Stage::Conversion, ErrorKind::Conversion),
        Error::Forbidden => (Stage::Admission, ErrorKind::Forbidden),
        Error::Limit => (Stage::Admission, ErrorKind::RateLimited),
        Error::Accounting(_) => (Stage::Settlement, ErrorKind::Internal),
        Error::Upstream(_) => (Stage::Connect, ErrorKind::Upstream),
        _ => (Stage::Scheduling, ErrorKind::Internal),
    };
    log.fail_at(stage, reason, e);
}

struct Decisions {
    remaining: u32,
    failed: Option<(CandidateId, Option<u16>)>,
    excluded: HashSet<u64>,
    busy: HashSet<u64>,
    wait_until: Option<Instant>,
    last: Option<Error>,
}

impl DispatchScope<'_> {
    fn current(&self) -> Result<(), Error> {
        if self
            .runtime()
            .signal(&self.verified.caller.identity)
            .load(Ordering::Acquire)
        {
            return Err(Error::Unavailable);
        }
        Ok(())
    }
    fn runtime(&self) -> &Runtime {
        &self.session.runtime
    }
}
impl Run<'_> {
    fn decisions(&self) -> Decisions {
        Decisions {
            remaining: self.runtime().config.attempts.get(),
            failed: None,
            excluded: HashSet::new(),
            busy: HashSet::new(),
            wait_until: None,
            last: None,
        }
    }

    fn strategy(&self) -> &crate::scheduler::policy::Strategy {
        self.policy
            .strategy(&self.access.scheduling(self.streaming))
    }

    fn retry(&self, state: &mut Decisions, id: CandidateId, failure: Failure) {
        let status = match failure {
            Failure::Rejected(code) => Some(code.as_u16()),
            _ => None,
        };
        if let Some(log) = &self.capture {
            log.trace(Stage::Scheduling, |_| Event::Retry {
                reason: status.map_or(ErrorKind::Transport, ErrorKind::http),
            });
        }
        let fallback = &self.strategy().on_failure;
        if matches!(fallback, Fallback::NextProvider)
            && let Some(choice) = self.plan.get(id)
        {
            self.plan
                .exclude_provider(&choice.target.provider, &mut state.excluded);
        } else if !matches!(fallback, Fallback::SameCredential) {
            state.excluded.insert(id.0);
        }
        state.failed = Some((id, status));
        state.last = Some(Error::Upstream(failure));
    }

    async fn choose(&self, state: &mut Decisions) -> Result<(CandidateId, Supply), Error> {
        let rt = self.runtime();
        let credentials = self.plan.credentials();
        loop {
            if state.remaining == 0 || Instant::now() >= self.deadline {
                return Err(state.last.take().unwrap_or(Error::Limit));
            }
            if state.failed.is_some() || state.last.is_some() || state.wait_until.is_some() {
                self.recheck().await?;
            }
            let supply = rt
                .store
                .supply(&credentials)
                .await
                .map_err(|_| Error::Unavailable)?;
            self.current()?;
            let trigger = if let Some((id, status)) = state.failed {
                let prev = &self.plan.get(id).ok_or(Error::NoTarget)?.target;
                Trigger::Retry {
                    provider: &prev.provider,
                    credential_id: &prev.credential_id,
                    status,
                }
            } else if state.wait_until.is_some() {
                Trigger::CapacityChanged
            } else {
                Trigger::Initial
            };
            let result = self.plan.select(Selection {
                streaming: self.streaming,
                supply: &supply,
                accounting: &rt.accounting,
                scheduler: rt.scheduler.as_ref(),
                policy: self.policy,
                trigger,
                attempts_left: state.remaining,
                deadline: state.wait_until.unwrap_or(self.deadline),
                excluded: &state.excluded,
                now_ms: now_ms(),
            });
            let capacity = match result {
                Ok(decision) => match decision.action {
                    Action::Select(id) => return Ok((id, supply)),
                    Action::WaitUntil(end) => Some(end),
                    Action::Stop => None,
                },
                Err(Error::NoTarget) => None,
                Err(Error::Unavailable) if !state.busy.is_empty() => None,
                Err(e) => return Err(state.last.take().unwrap_or(e)),
            };
            let until = capacity.or_else(|| match self.strategy().on_capacity {
                Capacity::WaitMillis(ms) if !state.busy.is_empty() => {
                    Instant::now().checked_add(Duration::from_millis(ms.get()))
                }
                _ => None,
            });
            let Some(until) = until else {
                return Err(state.last.take().unwrap_or(Error::NoTarget));
            };
            let until = *state.wait_until.get_or_insert(until.min(self.deadline));
            if Instant::now() >= until {
                return Err(state.last.take().unwrap_or(Error::Limit));
            }
            // Cache permits can be released on another instance without a local wakeup.
            sleep_until(
                (Instant::now() + Duration::from_millis(25))
                    .min(until)
                    .into(),
            )
            .await;
            for busy in state.busy.drain() {
                state.excluded.remove(&busy);
            }
        }
    }
}
impl DispatchScope<'_> {
    async fn recheck(&self) -> Result<(), Error> {
        if self.session.entrance.verify(&self.runtime().store).await? != *self.verified {
            return Err(Error::Forbidden);
        }
        Ok(())
    }
}
impl Run<'_> {
    async fn remember(&self, id: CandidateId) {
        if let Err(error) = self.plan.remember(id, self.runtime().cache.as_ref()).await {
            tracing::warn!(%error,"could not update session preference");
        }
    }

    fn conversion(&self, step: impl std::fmt::Display) {
        if let Some(log) = &self.capture {
            log.trace(Stage::Conversion, |r| Event::Converted {
                step: r.text(&step.to_string()),
            });
        }
    }
}
impl DispatchScope<'_> {
    fn log(&self, id: &str, ordinal: u32) -> Option<Capture> {
        self.runtime().capture(
            &self.verified.caller.identity,
            self.route,
            id,
            Some((&self.id, ordinal)),
        )
    }
}

/// One conversion attempt. Siblings share the target, remaining exchange
/// count, caller reservation, and only previously committed rewrite values.
struct Steps<'a, 'r> {
    run: &'a DispatchScope<'r>,
    choice: &'a Choice,
    supply: &'a Supply,
    ordinal: &'a mut u32,
    logical: &'a mut Logical,
    state: rewrite::Attempt,
    replay: Option<Replay>,
}

/// A reserved exchange. The send future has not been polled yet.
struct Pending {
    upload: Option<managed::Upload>,
    target: Target,
    physical: Physical,
    outgoing: exchange::Prepared,
    video: Option<crate::store::ledger::Attempt>,
}

struct Sent {
    physical: Physical,
    target: Target,
    reply: Response,
    context: Option<rewrite::Context>,
}

impl convert::Context for Steps<'_, '_> {
    type Error = Error;

    fn turn(&self) -> Turn {
        let config = &self.run.runtime().config;
        Turn {
            model: self.choice.target.model.clone(),
            client_model: self.run.route.model.clone(),
            event_limit: config.event_limit,
            limit: config.document_limit,
            replay: self.replay.clone().unwrap_or_default(),
            applied: self
                .run
                .capture
                .as_ref()
                .map(Capture::mappings)
                .unwrap_or_default(),
        }
    }

    /// A prerequisite must finish before a later step can use its values.
    /// Streamed uploads stay one-shot. Intermediate replies are bounded.
    async fn exchange(
        &mut self,
        step: convert::Step<'_>,
        operation: Operation,
        request: Request,
    ) -> Result<Response, Error> {
        self.run.recheck().await?;
        let (purpose, delivered) = match step {
            convert::Step::Part(name) => (name, true),
            convert::Step::Lookup(name) => (name, false),
        };
        let mut result = self.dispatch(purpose, operation, request, true).await?;
        if !result.reply.status.is_success() {
            let status = result.reply.status;
            drop(result.reply);
            result.physical.fail(evidence(status)).await?;
            return Err(Error::Upstream(Failure::Rejected(status)));
        }
        if delivered {
            result.physical.candidate().await?;
        } else {
            result.physical.complete(CostEvidence::Metered).await?;
        }
        if let Some(context) = result.context.take() {
            let key = format!("{purpose}_{}", self.ordinal);
            self.state
                .publish(&key, context)
                .map_err(|e| exchange::invalid(purpose, e.reason))?;
        }
        Ok(result.reply)
    }
}

impl Steps<'_, '_> {
    async fn dispatch(
        &mut self,
        name: &str,
        operation: Operation,
        request: Request,
        step: bool,
    ) -> Result<Sent, Error> {
        let pending = self.admit(name, operation, request).await?;
        self.receive(pending, step).await
    }

    async fn admit(
        &mut self,
        name: &str,
        operation: Operation,
        mut request: Request,
    ) -> Result<Pending, Error> {
        let run = self.run;
        let rt = run.runtime();
        if !self.logical.active() || *self.ordinal >= rt.config.max_exchanges.get() {
            return Err(Error::Limit);
        }
        let mut target = self.choice.target.clone();
        target.operation = operation;
        let channel = self.choice.channel.as_str();
        let native = self.choice.path.preserves_protocol();
        // A conversion already wrote the native name.
        let named = if native {
            run.route.model.clone()
        } else {
            target.model.clone()
        };
        let endpoint = rt.providers.get(&target.provider).ok_or(Error::NoTarget)?;
        let context = {
            let selected = exchange::select(run.access, &target, channel)?;
            let facts = exchange::facts(run.access, &selected, &target, run.streaming)?;
            let edits = if operation.kind() == run.route.operation.kind() {
                rt.edits(&run.rules, &selected)?
            } else {
                let native = Access::new(
                    run.rules.request().caller(),
                    operation.kind().as_str(),
                    run.route.model.as_deref(),
                )
                .map_err(|_| Error::Forbidden)?;
                let native_target = exchange::select(&native, &target, channel)?;
                rt.edits(&native.rules(), &native_target)?
            };
            let mut context = self.state.begin(&edits);
            let model = exchange::edit(&mut context, &facts, &mut request, named.as_deref())?;
            if model.is_some() {
                target.model = model;
            }
            context
        };
        if !endpoint
            .operations(target.model.as_deref())
            .contains(&operation)
            || (operation.transport() != Transport::Http
                && (operation.kind() != OperationKind::GenerateContent
                    || !endpoint.supports_socket()))
        {
            return Err(exchange::invalid(name, "unsupported native operation"));
        }
        let id = new_id();
        let work = self.logical.call().map_or(
            accounting::Work::First {
                id: &run.id,
                admitted_at_ms: run.started,
            },
            Work::Continue,
        );
        let prepared = rt
            .accounting
            .prepare(
                &run.rules,
                work,
                Dispatch {
                    id: &id,
                    purpose: name,
                    parent: None,
                    channel,
                    target: &target,
                    at_ms: now_ms(),
                    bounds: &run.session.bounds,
                    supply: self.supply,
                },
            )
            .map_err(|e| match e {
                accounting::Error::Forbidden => Error::Forbidden,
                other => Error::Accounting(other),
            })?;
        let log = run.log(&id, *self.ordinal + 1);
        let outgoing = exchange::Outgoing {
            request,
            target: &target,
            context,
            log,
        }
        .prepare(endpoint.as_ref(), rt.config.document_limit)?;
        let authorized =
            prepared
                .admit(&rt.store, rt.cache.clone())
                .await
                .map_err(|e| match e {
                    accounting::Refusal::Flow(limits::Refusal::Limited(_)) => Error::Capacity,
                    accounting::Refusal::Budget(ids)
                        if !run
                            .rules
                            .limits()
                            .iter()
                            .any(|id| ids.iter().any(|v| v == id)) =>
                    {
                        Error::CandidateQuota
                    }
                    accounting::Refusal::Flow(limits::Refusal::Backend(_))
                    | accounting::Refusal::Store(_) => Error::Unavailable,
                    _ => Error::Limit,
                })?;
        // Nothing is awaited between this check and the dispatch.
        if let Err(error) = run.current() {
            let _ = tokio::spawn(withdraw(rt.store.clone(), authorized)).await;
            return Err(error);
        }
        let video =
            (operation.kind() == OperationKind::CreateVideo).then(|| authorized.attempt.clone());
        *self.ordinal += 1;
        let physical = self.logical.start(authorized);
        Ok(Pending {
            upload: None,
            target,
            physical,
            outgoing,
            video,
        })
    }

    async fn receive(&self, pending: Pending, step: bool) -> Result<Sent, Error> {
        let Pending {
            upload,
            target,
            mut physical,
            outgoing,
            video,
        } = pending;
        let run = self.run;
        let rt = run.runtime();
        let operation = target.operation;
        let native = self.choice.path.preserves_protocol();
        let selected = exchange::select(run.access, &target, &self.choice.channel)?;
        let facts = exchange::facts(run.access, &selected, &target, run.streaming)?;
        let context;
        let sent = now_ms();
        let mut reply = match outgoing
            .send(
                physical.metering(if run.streaming {
                    rt.config.event_limit
                } else {
                    rt.config.document_limit
                }),
                rt.config.document_limit,
                facts,
            )
            .await
        {
            Ok(result) => {
                context = result.context;
                result.response
            }
            Err(error) => {
                let cost = match error {
                    Error::Upstream(Failure::Rejected(code)) => evidence(code),
                    _ => CostEvidence::Metered,
                };
                physical.fail(cost).await?;
                if matches!(error, Error::Upstream(Failure::Transport(_))) {
                    rt.health(&target, sent, None, self.supply).await;
                }
                return Err(error);
            }
        };
        physical.refused = reply.status.is_client_error();
        if matches!(
            reply.status,
            StatusCode::TOO_MANY_REQUESTS | StatusCode::UNAUTHORIZED
        ) {
            let seconds = reply
                .headers
                .get(http::header::RETRY_AFTER)
                .and_then(|v| v.to_str().ok()?.parse::<u32>().ok());
            rt.throttle(&target, sent, reply.status, seconds).await;
        } else {
            rt.health(&target, sent, Some(reply.status), self.supply)
                .await;
        }
        if reply.status.is_success() {
            if operation.kind() == OperationKind::ListModels {
                exchange::collect(&mut reply, rt.config.document_limit).await?;
                rt.router
                    .filter_models(run.rules.request().caller(), &target, &mut reply)?;
            }
            super::resources::filter(
                &*rt.cache,
                &run.verified.caller.identity,
                &target,
                &mut reply,
                rt.config.document_limit,
            )
            .await?;
        }
        // The caller never sees the upstream's ID behind a conversion.
        let interaction = operation.kind() == OperationKind::CreateInteraction;
        let continuation = native
            && reply.status.is_success()
            && (interaction
                || (operation.dialect() == Dialect::OpenAiResponses
                    && operation.kind() == OperationKind::GenerateContent));
        let sse = continuation
            && super::super::upstream::format(&reply.headers)
                == crate::engine::metering::Format::Sse;
        let binding = (needs_binding(operation.kind()) && reply.status.is_success())
            || (continuation && !sse);
        if step || binding {
            exchange::collect(&mut reply, rt.config.document_limit).await?;
        }
        let owner = &run.verified.caller.identity;
        if binding {
            let resource = run.bind(&target, &mut reply, video.as_ref()).await?;
            if let (Some(upload), Resource::File(id)) = (upload, resource) {
                managed::Files::new(rt, owner)
                    .save(upload, &target, &id)
                    .await?;
            }
        }
        if reply.status.is_success()
            || (reply.status == StatusCode::NOT_FOUND
                && operation.kind() == OperationKind::DeleteFile)
        {
            let deleted = match operation.kind() {
                OperationKind::DeleteFile => run
                    .route
                    .resources
                    .iter()
                    .find(|r| matches!(r, Resource::File(_)))
                    .cloned(),
                OperationKind::DeleteInteraction => run
                    .route
                    .resources
                    .iter()
                    .find(|r| matches!(r, Resource::Interaction(_)))
                    .cloned(),
                OperationKind::DeleteResponse => run
                    .route
                    .resources
                    .iter()
                    .find(|r| matches!(r, Resource::Response(_)))
                    .cloned(),
                OperationKind::DeleteConversation => run
                    .route
                    .resources
                    .iter()
                    .find(|r| matches!(r, Resource::Conversation(_)))
                    .cloned(),
                _ => None,
            };
            if let Some(resource) = deleted {
                if let Resource::File(id) = &resource {
                    managed::Files::new(rt, owner).remove(id).await?
                }
                routing::unbind(&*rt.cache, owner, &resource).await?;
            }
        }
        let context = if step {
            Some(context)
        } else {
            if sse {
                let owner = events::Continuation {
                    cache: rt.cache.clone(),
                    identity: run.verified.caller.identity.clone(),
                    interaction,
                    credential: target.credential_id.clone(),
                    ttl: rt.config.resource_ttl,
                };
                // The final event repeats the whole output.
                events::responses(&mut reply, context, facts, rt.config.document_limit, owner)?;
            } else {
                events::rewrite_stream(&mut reply, context, facts, rt.config.event_limit)?;
            }
            None
        };
        Ok(Sent {
            physical,
            target,
            reply,
            context,
        })
    }
}

/// Return all reservations of a dispatch that was never sent. Runs as a task,
/// so that it completes even if the caller stops waiting.
async fn withdraw(store: Store, authorized: Authorized) {
    let (call, caller_permit) = authorized.call.unzip();
    let attempt = (Side::Cost, authorized.attempt.id);
    for (side, id) in [attempt]
        .into_iter()
        .chain(call.map(|call| (Side::Sale, call.id)))
    {
        if let Err(error) = store.release(side, &id, now_ms()).await {
            tracing::warn!(%error, id, "unsent work not released");
        }
    }
    for permit in caller_permit.into_iter().chain([authorized.permit]) {
        if let Err(error) = permit.cancel().await {
            tracing::warn!(%error, "permit of unsent work not released");
        }
    }
}

fn evidence(status: StatusCode) -> CostEvidence {
    if status.is_client_error() {
        CostEvidence::Unconsumed
    } else {
        CostEvidence::Metered
    }
}

impl Runtime {
    // A generic 401 can be a refreshable credential. Only the channel can
    // establish permanent invalidity or exhaustion of a subscription.
    async fn throttle(&self, target: &Target, sent: i64, status: StatusCode, seconds: Option<u32>) {
        let received = now_ms();
        let scope = if status == StatusCode::UNAUTHORIZED {
            supply::Scope::default()
        } else {
            supply::Scope {
                models: target.model.as_ref().map_or(supply::Models::All, |m| {
                    supply::Models::Only(vec![m.clone()])
                }),
                operations: Some(vec![target.operation.kind().as_str().into()]),
            }
        };
        let observation = supply::Observation {
            subject: supply::Subject::credential(&target.credential_id),
            reading: supply::Reading {
                kind: supply::Kind::Rate,
                dimension: if status == StatusCode::UNAUTHORIZED {
                    "http/401".into()
                } else {
                    format!(
                        "http/429/{}/{}",
                        target.operation.kind().as_str(),
                        target.model.as_deref().unwrap_or_default()
                    )
                },
                scope,
                window_secs: None,
                level: supply::Level::Unknown,
                exhausted: Some(true),
                end: seconds
                    .map(|seconds| supply::End::Resets(received + i64::from(seconds) * 1000)),
                overage: false,
                source: supply::Source::Refusal,
                sent_at_ms: sent,
                received_at_ms: received,
            },
        };
        if let Err(error) = self.store.observe_supply(&[observation]).await {
            tracing::warn!(%error,"could not record credential cooldown");
        }
    }

    async fn health(
        &self,
        target: &Target,
        sent: i64,
        status: Option<StatusCode>,
        supply: &Supply,
    ) {
        let current = supply::Target {
            credential_id: &target.credential_id,
            model: target.model.as_deref(),
            operation: target.operation.kind().as_str(),
        };
        let result = match status {
            None
            | Some(
                StatusCode::BAD_GATEWAY
                | StatusCode::SERVICE_UNAVAILABLE
                | StatusCode::GATEWAY_TIMEOUT
                | StatusCode::INTERNAL_SERVER_ERROR,
            ) => self.store.record_failure(current, sent, now_ms()).await,
            Some(code)
                if code.is_success()
                    && supply
                        .target(current)
                        .is_some_and(|s| s.failure().is_some()) =>
            {
                self.store.clear_failures(current, sent).await.map(drop)
            }
            _ => return,
        };
        if let Err(error) = result {
            tracing::warn!(%error,"credential health update failed");
        }
    }
}

impl Run<'_> {
    async fn execute(
        &self,
        request: Request,
        logical: &mut Logical,
        history: &History,
        mut job: Option<&mut Job>,
    ) -> Result<(Target, Option<Physical>, Response), Error> {
        let mut state = self.decisions();
        let fallback = &self.strategy().on_failure;
        let mut ordinal = 0;
        let mut input = Some(request);
        let safe = matches!(
            input.as_ref().unwrap().method,
            Method::GET | Method::HEAD | Method::OPTIONS
        );
        loop {
            let (id, supply) = self.choose(&mut state).await?;
            let choice = self.plan.get(id).ok_or(Error::NoTarget)?;
            let mut source = if state.remaining > 1 && !matches!(fallback, Fallback::Stop)
                || self.plan.multiple()
                || matches!(self.strategy().on_capacity, Capacity::WaitMillis(_))
            {
                copy_request(input.as_ref().unwrap()).unwrap_or_else(|| input.take().unwrap())
            } else {
                input.take().unwrap()
            };
            let limit = self.runtime().config.document_limit;
            let native = choice.path == Path::Native;
            if !native {
                exchange::buffer(&mut source, limit).await?;
            }
            let records = || Records::new(self.runtime(), &self.verified.caller.identity);
            history.continuation.restore(&choice.target, &mut source)?;
            let converted = !choice.path.preserves_protocol();
            if job.is_some() && !converted && history.conversation.is_some() {
                return Err(exchange::invalid(
                    "background",
                    "the native background job cannot update a gateway conversation",
                ));
            }
            let mut worker = job.as_deref_mut().filter(|_| converted);
            let reserved = worker
                .as_deref()
                .map(|j| j.prepare(&mut source).map(str::to_owned))
                .transpose()?;
            let interaction =
                if converted && self.route.operation.kind() == OperationKind::CreateInteraction {
                    let mut turn = interaction::prepare(records(), &mut source, reserved)?;
                    turn.previous = history.continuation.previous().map(str::to_owned);
                    Some(turn)
                } else {
                    None
                };
            let upload = if self.route.operation.kind() == OperationKind::UploadFile {
                managed::Files::new(self.runtime(), &self.verified.caller.identity)
                    .capture(self.route.operation, &mut source)
            } else {
                None
            };
            let replay = match self.thread {
                Some(thread) => thread.prepare(
                    &mut source,
                    &choice.target,
                    choice.path.preserves_protocol(),
                )?,
                None => None,
            };
            if self.thread.is_some_and(Thread::has_history) {
                let identity = &self.verified.caller.identity;
                managed::Files::new(self.runtime(), identity)
                    .replay(
                        self.route.operation,
                        &mut source,
                        identity,
                        &choice.target.credential_id,
                    )
                    .await?;
            }
            let mut steps = Steps {
                run: self,
                choice,
                supply: &supply,
                ordinal: &mut ordinal,
                logical,
                state: Default::default(),
                replay,
            };
            let previous = *steps.ordinal;
            let (request, translate) = match choice.path {
                Path::Native => (source, None),
                Path::Convert(converter) => {
                    let (request, mut reply) = converter.convert(&mut steps, source).await?;
                    if let Some(job) = worker.as_deref_mut() {
                        job.reserve(
                            &mut reply,
                            interaction.as_ref(),
                            history.conversation.as_ref(),
                        )?;
                    }
                    self.conversion(format_args!(
                        "{} to {}",
                        converter.source().as_str(),
                        converter.target().dialect().as_str()
                    ));
                    (request, Some(reply))
                }
            };
            let copies = translate.as_ref().map_or(1, convert::Reply::calls);
            let repeated = if copies > 1 {
                if copies > self.runtime().config.max_exchanges.get() - *steps.ordinal {
                    return Err(Error::Limit);
                }
                Some(copy_request(&request).ok_or(Error::Unavailable)?)
            } else {
                None
            };
            let start = Instant::now();
            let flight = self.plan.begin(id).ok_or(Error::NoTarget)?;
            let purpose = if state.failed.is_some() {
                "retry"
            } else {
                "primary"
            };
            // Reserve the single caller sale before beginning any sibling. No
            // response headers are awaited until the whole batch can run.
            let result = match steps.admit(purpose, choice.target.operation, request).await {
                Ok(first) if copies > 1 => {
                    let mapping = translate.expect("only converted requests can split");
                    let request = repeated.expect("a split request is buffered");
                    let target = first.target.clone();
                    let width = flight.candidate_width().min(copies);
                    let jobs =
                        candidates::jobs(&steps, request, first, copies, self.deadline, flight);
                    let reply = mapping
                        .translate_many(jobs, width as usize)
                        .await
                        .map_err(Error::Reply)?;
                    if reply.status.is_success() {
                        self.remember(id).await;
                    }
                    return Ok((target, None, reply));
                }
                Ok(mut pending) => {
                    pending.upload = upload;
                    if let Some(job) = worker.as_deref_mut() {
                        job.start(&pending.target).await?;
                        job.wait(steps.receive(pending, false)).await
                    } else {
                        steps.receive(pending, false).await
                    }
                }
                Err(e) => Err(e),
            };
            let replayable = input.is_some() && *steps.ordinal <= previous + 1;
            let retry = replayable
                && !worker.as_deref().is_some_and(Job::started)
                && state.remaining > 1
                && self.plan.can_switch(id, fallback, &state.excluded);
            let Sent {
                target,
                physical,
                mut reply,
                ..
            } = match result {
                Ok(sent) => sent,
                Err(
                    e @ (Error::Capacity
                    | Error::CandidateQuota
                    | Error::Accounting(
                        accounting::Error::Unavailable
                        | accounting::Error::Unpriced
                        | accounting::Error::Pricing(_),
                    )),
                ) if replayable && *steps.ordinal == previous => {
                    if matches!(e, Error::Capacity) {
                        state.busy.insert(id.0);
                    }
                    state.last = Some(e);
                    state.excluded.insert(id.0);
                    continue;
                }
                Err(Error::Upstream(failure)) if retry && can_replay(safe, &failure) => {
                    state.remaining -= 1;
                    self.retry(&mut state, id, failure);
                    continue;
                }
                Err(e) => return Err(e),
            };
            let status = reply.status;
            if retry && can_replay(safe, &Failure::Rejected(status)) {
                drop(reply);
                physical.fail(evidence(status)).await?;
                state.remaining -= 1;
                self.retry(&mut state, id, Failure::Rejected(status));
                continue;
            }
            let delivered = async {
                if let Some(translate) = translate {
                    if !status.is_success() {
                        exchange::collect(&mut reply, limit).await?;
                    }
                    exchange::guard(&mut reply, physical.broken.clone());
                    let translated =
                        async { translate.translate(reply).await.map_err(Error::Reply) };
                    reply = match worker.as_deref_mut() {
                        Some(job) => job.wait(translated).await?,
                        None => translated.await?,
                    };
                }
                if reply.status.is_success() {
                    if let Some(job) = worker {
                        job.publish(
                            &mut reply,
                            interaction.as_ref(),
                            history.conversation.as_ref(),
                        )
                        .await?;
                    }
                    if let Some(interaction) = interaction {
                        reply = interaction.watch(&target, reply).await?;
                    }
                    if let Some(turn) = &history.conversation {
                        reply = turn.watch(&target, reply).await?;
                    }
                    if let Some(thread) = self.thread {
                        reply = thread.watch(reply).await?;
                    }
                }
                Ok(reply)
            };
            reply = match delivered.await {
                Ok(reply) => reply,
                Err(e) => {
                    // The upstream has done its work, so nothing is retried.
                    if status.is_success() && !physical.broken.load(Ordering::Relaxed) {
                        physical.complete(CostEvidence::Metered).await?;
                    } else {
                        physical.fail(evidence(status)).await?;
                    }
                    return Err(e);
                }
            };
            if status.is_success() {
                self.remember(id).await;
            }
            exchange::track(&mut reply, flight, start);
            return Ok((target, Some(physical), reply));
        }
    }

    async fn connect(&self, handshake: Handshake) -> Result<Connection, Error> {
        let mut state = self.decisions();
        let rt = self.runtime();
        loop {
            let (id, _) = self.choose(&mut state).await?;
            let choice = self.plan.get(id).ok_or(Error::NoTarget)?;
            let target = &choice.target;
            let endpoint = rt.providers.get(&target.provider).ok_or(Error::NoTarget)?;
            let selected = exchange::select(self.access, target, &choice.channel)?;
            let facts = exchange::facts(self.access, &selected, target, true)?;
            let edits = rt.edits(&self.rules, &selected)?;
            let mut context = edits.begin();
            let mut head = Request {
                method: handshake.method.clone(),
                path: handshake.path.clone(),
                query: handshake.query.clone(),
                headers: handshake.headers.clone(),
                body: (),
            };
            let bridge = matches!(choice.path, Path::Convert(_));
            let public = self.route.model.as_deref().unwrap_or_default();
            let native = target.model.as_deref().unwrap_or(public);
            if bridge {
                head = convert::duplex::handshake(
                    self.route.operation,
                    target.operation,
                    native,
                    head,
                )
                .map_err(Error::Conversion)?;
            }
            context.apply_with(Direction::Request, Unit::Query(&mut head.query), &facts);
            context.apply_with(Direction::Request, Unit::Headers(&mut head.headers), &facts);
            if let Some(query) = head.query.as_deref() {
                let mut pairs = form_urlencoded::Serializer::new(String::new());
                for (name, value) in form_urlencoded::parse(query.as_bytes()) {
                    if name == "model" {
                        if Some(value.as_ref()) != target.model.as_deref()
                            && Some(value.as_ref()) != self.route.model.as_deref()
                        {
                            return Err(Error::Forbidden);
                        }
                        pairs
                            .append_pair("model", target.model.as_deref().ok_or(Error::Forbidden)?);
                    } else {
                        pairs.append_pair(&name, &value);
                    }
                }
                head.query = Some(pairs.finish());
            }
            let connection_id = new_id();
            let log = self.log(
                &connection_id,
                rt.config.attempts.get() - state.remaining + 1,
            );
            if let Some(log) = &log {
                log.upstream(target);
                log.rewrites(context.changed());
            }
            let connect = endpoint
                .handshake(target, head, log)
                .map_err(Error::Upstream)?;
            let flight = self.plan.begin(id).ok_or(Error::NoTarget)?;
            state.remaining -= 1;
            let mut connection = match connect.await {
                Ok(c) => c,
                Err(failure)
                    if state.remaining > 0
                        && can_replay(true, &failure)
                        && !matches!(self.strategy().on_failure, Fallback::Stop) =>
                {
                    self.retry(&mut state, id, failure);
                    continue;
                }
                Err(e) => return Err(Error::Upstream(e)),
            };
            let duplex = Duplex {
                source: self.route.operation,
                retired: rt.signal(&self.verified.caller.identity).clone(),
                edits,
                ttl: rt.config.resource_ttl,
                entrance: self.session.entrance.clone(),
                store: rt.store.clone(),
                cache: rt.cache.clone(),
                accounting: rt.accounting.clone(),
                caller: self.verified.caller.clone(),
                grant: self.verified.grant.clone(),
                target: target.clone(),
                channel: choice.channel.clone(),
                product: self.route.model.clone(),
                connection_id,
                bounds: (*self.session.bounds).clone(),
            };
            connection.socket = duplex.wrap(connection.socket).await?;
            if bridge {
                connection.socket = convert::duplex::bridge(
                    self.route.operation,
                    target.operation,
                    public,
                    native,
                    connection.socket,
                    rt.config.event_limit,
                )
                .map_err(Error::Conversion)?;
                connection.subprotocol = (self.route.operation.kind()
                    == OperationKind::ConnectRealtime
                    && handshake
                        .headers
                        .contains_key(http::header::SEC_WEBSOCKET_PROTOCOL))
                .then(|| "realtime".into());
            }
            connection.socket.incoming = Box::pin(futures_util::StreamExt::map(
                connection.socket.incoming,
                move |item| {
                    let _ = &flight;
                    item
                },
            ));
            self.remember(id).await;
            return Ok(connection);
        }
    }
}

fn copy_request(request: &Request) -> Option<Request> {
    let Body::Complete(bytes) = &request.body else {
        return None;
    };
    Some(Request {
        method: request.method.clone(),
        path: request.path.clone(),
        query: request.query.clone(),
        headers: request.headers.clone(),
        body: Body::Complete(bytes.clone()),
    })
}

fn can_replay(safe: bool, failure: &Failure) -> bool {
    match failure {
        Failure::Transport(_) => safe,
        Failure::Rejected(status) => {
            matches!(
                *status,
                StatusCode::TOO_MANY_REQUESTS | StatusCode::UNAUTHORIZED
            ) || safe && status.is_server_error()
        }
        Failure::InvalidResponse(_) => false,
    }
}

fn needs_binding(kind: OperationKind) -> bool {
    matches!(
        kind,
        OperationKind::UploadFile
            | OperationKind::CreateConversation
            | OperationKind::CreateVoice
            | OperationKind::CreateVideo
            | OperationKind::CreateRealtimeCall
            | OperationKind::CreateLiveCall
    )
}

impl DispatchScope<'_> {
    async fn bind(
        &self,
        target: &Target,
        reply: &mut Response,
        video: Option<&crate::store::ledger::Attempt>,
    ) -> Result<Resource, Error> {
        #[derive(serde::Deserialize)]
        struct Ref {
            id: Option<String>,
            name: Option<String>,
            file: Option<Box<Ref>>,
        }
        let Body::Complete(bytes) = &reply.body else {
            return Err(Error::Unavailable);
        };
        let parsed = serde_json::from_slice::<Ref>(bytes).ok();
        let id = parsed
            .and_then(|v| {
                v.id.or(v.name)
                    .or_else(|| v.file.and_then(|f| f.name.or(f.id)))
            })
            .or_else(|| {
                reply
                    .headers
                    .get(http::header::LOCATION)?
                    .to_str()
                    .ok()?
                    .rsplit('/')
                    .next()
                    .map(str::to_owned)
            })
            .ok_or_else(|| exchange::invalid("id", "missing upstream resource identifier"))?;
        if let Some(attempt) = video {
            crate::engine::settlement::video::bind(&self.runtime().store, attempt, &id)
                .await
                .map_err(Error::Accounting)?;
        }
        let resource = match target.operation.kind() {
            OperationKind::GenerateContent => {
                let issued = serde_json::from_slice::<routing::Issued>(bytes)
                    .map_err(|_| exchange::invalid("output", "not a Responses object"))?;
                issued
                    .hold(
                        self.runtime().cache.as_ref(),
                        &self.verified.caller.identity,
                        &target.credential_id,
                        self.runtime().config.resource_ttl,
                    )
                    .await?;
                Resource::Response(id)
            }
            OperationKind::CreateConversation => Resource::Conversation(id),
            OperationKind::CreateInteraction => Resource::Interaction(id),
            OperationKind::CreateVoice => Resource::Voice(id),
            OperationKind::UploadFile => Resource::File(id),
            OperationKind::CreateVideo => Resource::Job(id),
            _ => Resource::RealtimeCall(id),
        };
        routing::bind(
            self.runtime().cache.as_ref(),
            &self.verified.caller.identity,
            &resource,
            &target.credential_id,
            self.runtime().config.resource_ttl,
        )
        .await?;
        Ok(resource)
    }
}
