//! Vendor operations are compiled against each routed model before publication.
pub(super) mod models;
mod quota;
mod refusal;
pub(super) mod service;
mod supply;

pub(super) use supply::Observer;

use super::{Auth, detect_events, wire};
use crate::{
    Connection,
    channel::{
        Failure, Target,
        builtin::{Account, Provider},
    },
    client, config,
    convert::generation::Requirements,
    engine::{Capture, execution::Endpoint},
    protocol::{Dialect, Operation, OperationKind, Transport},
    store::supply::Source,
    transport::{Handshake, Request, Response},
};
use futures_util::future::BoxFuture;
use http::{
    HeaderMap, StatusCode,
    header::{self, SEC_WEBSOCKET_PROTOCOL},
};
use std::{collections::BTreeMap, sync::Arc};

#[derive(Default, PartialEq, Eq)]
struct Capabilities {
    operations: Vec<Operation>,
    /// HTTP generations with only one form of reply.
    stream_only: Vec<Operation>,
    unary_only: Vec<Operation>,
}

pub(super) struct Vendor {
    provider: Arc<Provider>,
    auth: Auth,
    default: Capabilities,
    models: BTreeMap<String, Capabilities>,
    websocket: bool,
    function_tools_only: bool,
    limits: Limits,
}

impl Vendor {
    pub(super) fn new(
        provider: Provider,
        config: &config::Provider,
        auth: Auth,
        observer: Arc<Observer>,
    ) -> Self {
        let provider = Arc::new(provider);
        let websocket = provider.websocket();
        let compile = |model: Option<&str>| {
            let mut result = Capabilities::default();
            for operation in wire::all() {
                if operation.transport() == Transport::WebSocket && !websocket {
                    continue;
                }
                let unary = provider.supports(operation, model, false);
                let stream = matches!(
                    operation.kind(),
                    OperationKind::GenerateContent | OperationKind::CreateInteraction
                ) && provider.supports(operation, model, true);
                if !unary && !stream {
                    continue;
                }
                result.operations.push(operation);
                if wire::streams(operation) {
                    if !unary {
                        result.stream_only.push(operation);
                    } else if !stream {
                        result.unary_only.push(operation);
                    }
                }
            }
            result
        };
        let default = compile(None);
        let mut models = BTreeMap::new();
        for model in config.upstream_models() {
            let capabilities = compile(Some(model));
            if capabilities != default {
                models.insert(model.clone(), capabilities);
            }
        }
        Self {
            default,
            models,
            websocket,
            function_tools_only: provider.function_tools_only(),
            limits: Limits {
                models: config.upstream_models().cloned().collect(),
                provider: provider.clone(),
                observer,
            },
            provider,
            auth,
        }
    }

    fn capabilities(&self, model: Option<&str>) -> &Capabilities {
        model
            .and_then(|m| self.models.get(m))
            .unwrap_or(&self.default)
    }
}

/// The limits reported in the headers of ordinary responses.
#[derive(Clone)]
struct Limits {
    provider: Arc<Provider>,
    observer: Arc<Observer>,
    models: Arc<[String]>,
}

impl Limits {
    async fn observe(
        &self,
        account: &Account,
        target: &Target,
        sent: i64,
        status: StatusCode,
        headers: &HeaderMap,
    ) {
        let limits = self
            .provider
            .observe(account, target, status, headers, &self.models);
        self.observer
            .record(&account.id, limits, Source::Headers, sent)
            .await;
    }
}

impl Auth {
    async fn account(&self, provider: &Arc<Provider>, id: &str) -> Result<Arc<Account>, Failure> {
        if !self.profile.credential_ids.contains(id) {
            return Err(Failure::Unavailable("credential not permitted".into()));
        }
        self.credentials
            .vendor(id, provider)
            .await
            .map_err(|_| Failure::Unavailable("channel credential unavailable".into()))
    }
}

// Never let an ingress credential become a vendor credential, including on
// channels that forward user-configured headers.
fn sanitize<B>(request: &mut Request<B>) {
    for key in [
        "authorization",
        "x-api-key",
        "api-key",
        "x-goog-api-key",
        "cookie",
        "proxy-authorization",
        "openai-organization",
        "openai-project",
    ] {
        request.headers.remove(key);
    }
}

impl Endpoint for Vendor {
    fn usage_supplement(&self) -> Option<Arc<dyn crate::metering::Supplement>> {
        self.provider.usage_supplement()
    }
    fn tracks_exchanges(&self) -> bool {
        true
    }
    fn operations(&self, model: Option<&str>) -> &[Operation] {
        &self.capabilities(model).operations
    }

    fn serves(&self, model: Option<&str>, operation: Operation, stream: bool) -> bool {
        let capabilities = self.capabilities(model);
        let missing = if stream {
            &capabilities.unary_only
        } else {
            &capabilities.stream_only
        };
        capabilities.operations.contains(&operation) && !missing.contains(&operation)
    }

    fn generation_requirements(&self, model: Option<&str>, operation: Operation) -> Requirements {
        if operation.kind() != OperationKind::GenerateContent
            || operation.transport() != Transport::Http
        {
            return Requirements::default();
        }
        Requirements {
            stream_only: self.capabilities(model).stream_only.contains(&operation),
            function_tools_only: self.function_tools_only
                && operation.dialect() == Dialect::OpenAiChat,
        }
    }

    fn prepare(
        &self,
        target: &Target,
        mut request: Request,
        log: Option<Capture>,
    ) -> Result<BoxFuture<'static, Result<Response, Failure>>, Failure> {
        let (auth, provider, target) = (self.auth.clone(), self.provider.clone(), target.clone());
        let limits = self.limits.clone();
        Ok(Box::pin(async move {
            let account = auth.account(&provider, &target.credential_id).await?;
            sanitize(&mut request);
            wire::prepare_model(&target, &mut request).await?;
            if target.operation.dialect() == Dialect::Claude {
                request
                    .headers
                    .entry("anthropic-version")
                    .or_insert(http::HeaderValue::from_static("2023-06-01"));
            }
            if let Some(log) = &log {
                log.request(&auth.profile.base, &mut request);
            }
            let sent = supply::now_ms();
            match provider.send(account.clone(), &target, request).await {
                Ok(mut response) => {
                    limits
                        .observe(&account, &target, sent, response.status, &response.headers)
                        .await;
                    response.headers.remove(header::SET_COOKIE);
                    detect_events(target.operation, &mut response).await;
                    if let Some(log) = log {
                        log.response(&mut response);
                    }
                    refusal::check(&provider, &account, &target, response).await
                }
                Err(e) => {
                    if let Some(log) = log {
                        log.fail(&"vendor request failed");
                    }
                    Err(e)
                }
            }
        }))
    }

    fn renew(&self, target: &Target, refused: i64) -> BoxFuture<'static, bool> {
        let (auth, provider) = (self.auth.clone(), self.provider.clone());
        let id = target.credential_id.clone();
        Box::pin(async move {
            let renewed = auth.credentials.recover(&id, &provider, refused).await;
            if let Err(error) = &renewed {
                tracing::warn!(credential = %id, %error, "refused credential not renewed");
            }
            renewed.is_ok()
        })
    }

    fn supports_socket(&self) -> bool {
        self.websocket
    }

    fn handshake(
        &self,
        target: &Target,
        mut request: Handshake,
        log: Option<Capture>,
    ) -> Result<BoxFuture<'static, Result<Connection, Failure>>, Failure> {
        let (auth, provider, target) = (self.auth.clone(), self.provider.clone(), target.clone());
        let limits = self.limits.clone();
        Ok(Box::pin(async move {
            let account = auth.account(&provider, &target.credential_id).await?;
            sanitize(&mut request);
            wire::handshake_model(&target, &mut request)?;
            if let Some(log) = &log {
                log.request_head(&auth.profile.base, &request);
            }
            let sent = supply::now_ms();
            match provider.connect(account.clone(), &target, request).await? {
                client::Connection::Connected { handshake, socket } => {
                    limits
                        .observe(
                            &account,
                            &target,
                            sent,
                            handshake.status,
                            &handshake.headers,
                        )
                        .await;
                    let socket = if let Some(log) = log {
                        log.response_head(&handshake);
                        log.socket(socket)
                    } else {
                        socket
                    };
                    let subprotocol = handshake
                        .headers
                        .get(SEC_WEBSOCKET_PROTOCOL)
                        .and_then(|v| v.to_str().ok())
                        .map(str::to_owned);
                    Ok(Connection {
                        target: Some(target),
                        subprotocol,
                        socket,
                    })
                }
                client::Connection::Rejected(mut r) => {
                    limits
                        .observe(&account, &target, sent, r.status, &r.headers)
                        .await;
                    if let Some(log) = log {
                        log.response(&mut r);
                    }
                    r.headers.remove(header::SET_COOKIE);
                    let r = refusal::check(&provider, &account, &target, r).await?;
                    Err(Failure::Rejected(r.status))
                }
            }
        }))
    }
}
