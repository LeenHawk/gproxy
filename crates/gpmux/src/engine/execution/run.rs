use super::{Converted, Preview, Runtime, Session, exchange, new_id, now_ms, session::Verified};
use crate::{
    Call, Connect, Connection, Error, Reply, Route,
    billing::policy::Applicable,
    channel::{Failure, Target},
    convert::Assessment,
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
    protocol::{Operation, Transport},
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
    time::{Duration, Instant},
};
use tokio::time::sleep_until;

struct Run<'a> {
    session: &'a Session,
    verified: &'a Verified,
    route: &'a Route,
    access: &'a Access<'a>,
    rules: Applicable<'a, 'a>,
    policy: &'a Policy,
    plan: routing::Plan<'a>,
    streaming: bool,
    id: String,
    started: i64,
    deadline: Instant,
    capture: Option<Capture>,
}

impl Session {
    async fn plan<'a>(
        &'a self,
        route: &'a Route,
        verified: &'a Verified,
        access: &'a Access<'a>,
        input: Preview<'_>,
        deadline: Instant,
    ) -> Result<Run<'a>, Error> {
        let rt = &self.runtime;
        super::resources::check(route)?;
        let policy = match access.strategy() {
            Some(s) => rt.config.strategies.get(s.plan).ok_or(Error::Unavailable)?,
            None => &rt.config.default,
        };
        let socket = route.operation.transport() == Transport::WebSocket;
        let id = new_id();
        let started = now_ms();
        let plan = rt
            .router
            .plan(route, access, rt.cache.as_ref(), |target| {
                let Some(endpoint) = rt.providers.get(&target.provider) else {
                    return Ok(None);
                };
                if socket && !endpoint.supports_socket() {
                    return Ok(None);
                }
                let supported = endpoint.operations(target.model.as_deref());
                if supported.contains(&target.operation) {
                    return Ok(Some(Path::Native));
                }
                if socket {
                    return Ok(None);
                }
                let Some(adapter) = &rt.conversion else {
                    return Ok(None);
                };
                match adapter
                    .assess(route, input, target, supported)
                    .map_err(Error::Conversion)?
                {
                    Assessment::Available(plan) => Ok(Some(Path::Convert(plan))),
                    Assessment::Unsupported(_) => Ok(None),
                }
            })
            .await?;
        let streaming = socket || input.streaming;
        let capture = rt.capture(&verified.caller.identity, route, &id, None);
        Ok(Run {
            session: self,
            verified,
            route,
            access,
            rules: access.rules(),
            policy,
            plan,
            streaming,
            id,
            started,
            deadline,
            capture,
        })
    }

    pub(super) async fn http(&self, call: Call, deadline: Instant) -> Result<Reply, Error> {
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
        exchange::sanitize(&mut request);
        let mut input = Preview {
            headers: &request.headers,
            body: match &request.body {
                Body::Complete(b) => Some(b),
                Body::Stream(_) => None,
            },
            streaming: false,
        };
        let (streaming, previous) = input.metadata(route.model.as_deref())?;
        input.streaming = streaming;
        if route.operation.dialect() == crate::protocol::Dialect::OpenAiResponses
            && let Some(id) = previous
        {
            route.resources.push(crate::Resource::Response(id));
        }
        let mut run = tokio::time::timeout_at(
            deadline.into(),
            self.plan(&route, &verified, &access, input, deadline),
        )
        .await
        .map_err(|_| Error::Limit)??;
        if let Some(log) = &run.capture {
            log.request("", &mut request);
        }
        let mut logical = Logical::new(rt.store.clone(), rt.accounting.clone());
        let result =
            match tokio::time::timeout_at(deadline.into(), run.execute(request, &mut logical))
                .await
                .unwrap_or(Err(Error::Limit))
            {
                Ok((target, physical, response)) => physical
                    .respond(logical, response, rt.config.stream_idle)
                    .await
                    .map(|response| Reply { target, response }),
                Err(e) => logical.fail().await.and(Err(e)),
            };
        if let Some(log) = run.capture.take() {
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
        let mut run = self
            .plan(
                &route,
                &verified,
                &access,
                Preview {
                    headers: &handshake.headers,
                    streaming: true,
                    body: None,
                },
                deadline,
            )
            .await?;
        if let Some(log) = &run.capture {
            log.socket_dialect(route.operation.dialect());
            log.request_head("", &handshake);
        }
        let mut connection = match run.connect(handshake).await {
            Ok(connection) => connection,
            Err(e) => {
                if let Some(log) = run.capture.take() {
                    record_failure(log, &e);
                }
                return Err(e);
            }
        };
        if let Some(log) = run.capture.take() {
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

impl Preview<'_> {
    fn metadata(&self, product: Option<&str>) -> Result<(bool, Option<String>), Error> {
        #[derive(serde::Deserialize)]
        struct Metadata<'a> {
            #[serde(borrow)]
            model: Option<std::borrow::Cow<'a, str>>,
            stream: Option<bool>,
            previous_response_id: Option<String>,
        }
        let accepts_events = || {
            self.headers
                .get(http::header::ACCEPT)
                .is_some_and(|v| v.as_bytes().windows(17).any(|w| w == b"text/event-stream"))
        };
        if let Some(bytes) = self.body
            && !bytes.is_empty()
            && super::super::upstream::format(self.headers) == crate::engine::metering::Format::Json
            && bytes.iter().find(|b| !b.is_ascii_whitespace()) == Some(&b'{')
        {
            let fields = serde_json::from_slice::<Metadata>(bytes)
                .map_err(|_| exchange::invalid("body", "invalid request metadata"))?;
            if fields.model.is_some() && fields.model.as_deref() != product {
                return Err(Error::Forbidden);
            }
            return Ok((
                fields.stream.unwrap_or_else(accepts_events),
                fields.previous_response_id,
            ));
        }
        Ok((accepts_events(), None))
    }
}

fn record_failure(log: Capture, e: &Error) {
    let (stage, reason) = match e {
        Error::Conversion(_) => (Stage::Conversion, ErrorKind::Conversion),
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

impl Run<'_> {
    fn current(&self) -> Result<(), Error> {
        if self
            .runtime()
            .signal(&self.verified.caller.identity)
            .load(std::sync::atomic::Ordering::Acquire)
        {
            return Err(Error::Unavailable);
        }
        Ok(())
    }
    fn runtime(&self) -> &Runtime {
        &self.session.runtime
    }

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

    async fn recheck(&self) -> Result<(), Error> {
        if self.session.entrance.verify(&self.runtime().store).await? != *self.verified {
            return Err(Error::Forbidden);
        }
        Ok(())
    }

    async fn remember(&self, id: CandidateId) {
        if let Err(error) = self.plan.remember(id, self.runtime().cache.as_ref()).await {
            tracing::warn!(%error,"could not update session preference");
        }
    }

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
pub struct Steps<'a, 'r> {
    run: &'a Run<'r>,
    choice: &'a Choice,
    supply: &'a Supply,
    ordinal: &'a mut u32,
    logical: &'a mut Logical,
    state: rewrite::Attempt,
}

struct Sent {
    physical: Physical,
    target: Target,
    reply: Response,
    context: Option<rewrite::Context>,
}

impl Steps<'_, '_> {
    pub fn target(&self) -> &Target {
        &self.choice.target
    }
    pub fn deadline(&self) -> Instant {
        self.run.deadline
    }
    pub fn owner(&self) -> String {
        self.run.verified.caller.identity.namespace()
    }

    /// A prerequisite must finish before a later step can use its values.
    /// Streamed uploads stay one-shot. Intermediate replies are bounded.
    pub async fn exchange(
        &mut self,
        name: &str,
        operation: Operation,
        request: Request,
    ) -> Result<Response, Error> {
        self.run.recheck().await?;
        let mut result = self.dispatch(name, operation, request, true).await?;
        if !result.reply.status.is_success() {
            let status = result.reply.status;
            drop(result.reply);
            result.physical.fail(evidence(status)).await?;
            return Err(Error::Upstream(Failure::Rejected(status)));
        }
        result.physical.complete(CostEvidence::Metered).await?;
        if let Some(context) = result.context.take() {
            self.state
                .publish(name, context)
                .map_err(|e| exchange::invalid(name, e.reason))?;
        }
        Ok(result.reply)
    }

    async fn dispatch(
        &mut self,
        name: &str,
        operation: Operation,
        mut request: Request,
        step: bool,
    ) -> Result<Sent, Error> {
        let run = self.run;
        let rt = run.runtime();
        if !self.logical.active() || *self.ordinal >= rt.config.max_exchanges.get() {
            return Err(Error::Limit);
        }
        let mut target = self.choice.target.clone();
        target.operation = operation;
        let channel = self.choice.channel.as_str();
        let endpoint = rt.providers.get(&target.provider).ok_or(Error::NoTarget)?;
        let mut context = {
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
            if let Some(model) = exchange::edit(
                &mut context,
                &facts,
                &mut request,
                run.route.model.as_deref(),
            )? {
                target.model = Some(model);
            }
            context
        };
        if !endpoint
            .operations(target.model.as_deref())
            .contains(&operation)
            || operation.transport() != Transport::Http
        {
            return Err(exchange::invalid(name, "unsupported native operation"));
        }
        let selected = exchange::select(run.access, &target, channel)?;
        let facts = exchange::facts(run.access, &selected, &target, run.streaming)?;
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
            facts,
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
        let mut physical = self.logical.start(authorized);
        let sent = now_ms();
        let mut reply = match outgoing
            .send(
                physical.metering(if run.streaming {
                    rt.config.event_limit
                } else {
                    rt.config.document_limit
                }),
                rt.config.document_limit,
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
        let continuation = reply.status.is_success()
            && operation.dialect() == crate::protocol::Dialect::OpenAiResponses
            && operation.kind() == OperationKind::GenerateContent;
        let sse = continuation
            && super::super::upstream::format(&reply.headers)
                == crate::engine::metering::Format::Sse;
        let binding = (needs_binding(operation.kind()) && reply.status.is_success())
            || (continuation && !sse);
        if step || binding {
            exchange::collect(&mut reply, rt.config.document_limit).await?;
        }
        if binding {
            run.bind(&target, &mut reply, video.as_ref()).await?;
        }
        let context = if step {
            Some(context)
        } else {
            if sse {
                let owner = events::Continuation {
                    cache: rt.cache.clone(),
                    identity: run.verified.caller.identity.clone(),
                    credential: target.credential_id.clone(),
                    ttl: rt.config.resource_ttl,
                };
                events::responses(&mut reply, context, facts, rt.config.event_limit, owner)?;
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
    ) -> Result<(Target, Physical, Response), Error> {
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
            let mut steps = Steps {
                run: self,
                choice,
                supply: &supply,
                ordinal: &mut ordinal,
                logical,
                state: Default::default(),
            };
            let source = if state.remaining > 1 && !matches!(fallback, Fallback::Stop)
                || self.plan.multiple()
                || matches!(self.strategy().on_capacity, Capacity::WaitMillis(_))
            {
                copy_request(input.as_ref().unwrap()).unwrap_or_else(|| input.take().unwrap())
            } else {
                input.take().unwrap()
            };
            let previous = *steps.ordinal;
            let (native, request, translate) = match &choice.path {
                Path::Native => (choice.target.operation, source, None),
                Path::Convert(plan) => {
                    let adapter = self.runtime().conversion.as_ref().ok_or(Error::NoTarget)?;
                    let Converted {
                        operation,
                        request,
                        response,
                    } = adapter.prepare(plan, source, &mut steps).await?;
                    if let Some(log) = &self.capture {
                        log.trace(Stage::Conversion, |r| Event::Converted {
                            step: r.text(plan.path),
                        });
                    }
                    (operation, request, Some(response))
                }
            };
            let start = Instant::now();
            let flight = self.plan.begin(id).ok_or(Error::NoTarget)?;
            let result = steps
                .dispatch(
                    if state.failed.is_some() {
                        "retry"
                    } else {
                        "primary"
                    },
                    native,
                    request,
                    false,
                )
                .await;
            let replayable = input.is_some() && *steps.ordinal <= previous + 1;
            let retry = replayable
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
            if status.is_success() {
                if let Some(translate) = translate {
                    reply = translate(reply).await?;
                }
                self.remember(id).await;
            }
            exchange::track(&mut reply, flight, start);
            return Ok((target, physical, reply));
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

use crate::protocol::OperationKind;
fn needs_binding(kind: OperationKind) -> bool {
    matches!(
        kind,
        OperationKind::UploadFile
            | OperationKind::CreateVoice
            | OperationKind::CreateVideo
            | OperationKind::CreateRealtimeCall
            | OperationKind::CreateLiveCall
    )
}

impl Run<'_> {
    async fn bind(
        &self,
        target: &Target,
        reply: &mut Response,
        video: Option<&crate::store::ledger::Attempt>,
    ) -> Result<(), Error> {
        use crate::Resource;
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
            OperationKind::GenerateContent => Resource::Response(id),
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
        .await
    }
}
