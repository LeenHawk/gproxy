mod credentials;
mod endpoints;
mod model;
mod network;
mod profiles;
mod routing;
mod seal;
pub use profiles::{
    ImportChanges, ImportConfiguration, ImportPreview, ImportResult, ProfileView, SaveProfile,
    SettingValue,
};
mod vendor;
mod wire;

pub(crate) use credentials::now_ms;
pub use credentials::{CredentialError, Credentials};
pub(crate) use seal::open_key;
pub use seal::{ResealError, seal_key};
pub use vendor::models::{VendorModel, VendorModels};
pub use wire::operation_key;
pub(crate) use wire::{all as known_operations, streams, transport_name};

use crate::{
    Connection,
    channel::{Failure, Target, builtin},
    client::{self, ClientPool, ConnectionConfig, OutboundClient},
    config::{Document, EndpointFactory, Network, Provider, Snapshot},
    engine::{Capture, execution::Endpoint},
    management::ManagementError,
    protocol::Operation,
    transport::{Handshake, Request, Response},
};
use futures_util::future::BoxFuture;
use http::header::SEC_WEBSOCKET_PROTOCOL;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashSet},
    net::IpAddr,
    sync::Arc,
};
use vendor::Observer;

/// The only OpenAI API of an upstream, from before operations had routes. Read
/// from stored profiles and seed files, and turned into `operation_routes`.
#[derive(Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum OpenAiApi {
    #[default]
    Both,
    Chat,
    Responses,
}

/// Which vendor CLI routes callers may use beside model calls.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum Services {
    Off,
    /// Gateway answers and vendor reads.
    #[default]
    Read,
    /// Also calls that change the shared account, such as uploads and tasks.
    Full,
}

fn validate_channel(channel: &str, api: OpenAiApi) -> Result<(), &'static str> {
    if channel == "openai" {
        return Ok(());
    }
    if !matches!(channel, "claude" | "gemini") && !builtin::available(channel) {
        return Err("unknown channel");
    }
    if api != OpenAiApi::Both {
        return Err("openai_api requires the openai channel");
    }
    Ok(())
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Profile {
    /// A vendor profile can only be used with the channel it was created for.
    pub channel: String,
    pub channel_config: Option<serde_json::Map<String, serde_json::Value>>,
    pub base_url: String,
    /// Full URLs by operation key; other operations use the base URL.
    pub endpoints: BTreeMap<String, String>,
    /// Replaced by `operation_routes` of the provider.
    pub openai_api: OpenAiApi,
    pub websocket: bool,
    pub token_url: Option<String>,
    /// Plain keys and OAuth JSON instead of vendor accounts. Outlives the
    /// token URL, so the stored credentials stay readable without one.
    pub generic: bool,
    pub setup_network: Option<crate::config::NetworkBinding>,
    pub credential_ids: Vec<String>,
    pub services: Services,
}

impl Profile {
    pub fn uses_vendor(&self) -> bool {
        !matches!(self.channel.as_str(), "claude" | "gemini")
            && !(self.channel == "openai" && (self.generic || self.token_url.is_some()))
    }
}

pub struct Channels {
    cache: Arc<dyn crate::cache::Cache>,
    credentials: Credentials,
    profiles: profiles::Registry,
    defaults: Network,
    observer: Arc<Observer>,
}

/// Add the headers that the instance forwards on every channel.
fn forward(settings: &mut serde_json::Value, headers: &[String]) {
    let Some(settings) = settings.as_object_mut().filter(|_| !headers.is_empty()) else {
        return;
    };
    let own = settings
        .entry("allowed_headers")
        .or_insert_with(|| serde_json::json!([]));
    if let Some(own) = own.as_array_mut() {
        own.extend(headers.iter().map(|name| name.as_str().into()));
    }
}

pub(crate) fn trusted(raw: &str) -> Result<(), &'static str> {
    const INVALID: &str =
        "profile URL must be HTTPS (or loopback HTTP) without credentials, query or fragment";
    let uri: http::Uri = raw.parse().map_err(|_| INVALID)?;
    let authority = uri.authority().ok_or(INVALID)?;
    let host = authority
        .host()
        .trim_start_matches('[')
        .trim_end_matches(']');
    let loopback = host.eq_ignore_ascii_case("localhost")
        || host.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback());
    let secure = match uri.scheme_str() {
        Some("https") => true,
        Some("http") => loopback,
        _ => false,
    };
    if !secure
        || host.is_empty()
        || authority.as_str().contains('@')
        || uri.query().is_some()
        || raw.contains('#')
    {
        return Err(INVALID);
    }
    Ok(())
}

/// A validated profile: the only place its credentials may be sent.
struct Bound {
    revision: i64,
    provider_id: String,
    channel: String,
    vendor: Option<serde_json::Value>,
    connection: ConnectionConfig,
    base: String,
    endpoint_urls: BTreeMap<String, String>,
    endpoints: Arc<builtin::Endpoints>,
    openai_api: OpenAiApi,
    websocket: bool,
    token_url: Option<String>,
    setup_network: Option<crate::config::NetworkBinding>,
    credential_ids: HashSet<String>,
    services: Services,
}

impl Channels {
    /// A login may precede publication of the provider. Use only a trusted
    /// profile and a credential ID that the host bound to that profile.
    pub async fn account_provider(
        &self,
        snapshot: &Snapshot,
        name: &str,
        id: &str,
    ) -> Result<builtin::Provider, ManagementError> {
        let profile = self.profile(name).await?;
        if !profile.credential_ids.contains(id) {
            return Err(ManagementError::Forbidden);
        }
        self.connect(snapshot, name, &profile, id).await
    }

    /// For a sign-in whose credential does not exist yet.
    pub async fn new_account(
        &self,
        snapshot: &Snapshot,
        name: &str,
    ) -> Result<builtin::Provider, ManagementError> {
        let profile = self.profile(name).await?;
        self.connect(snapshot, name, &profile, "").await
    }

    /// Whether credentials are plain keys or OAuth JSON instead of vendor accounts.
    pub async fn generic(&self, name: &str) -> Result<bool, ManagementError> {
        Ok(self.profile(name).await?.vendor.is_none())
    }

    async fn connect(
        &self,
        snapshot: &Snapshot,
        name: &str,
        profile: &Arc<Bound>,
        id: &str,
    ) -> Result<builtin::Provider, ManagementError> {
        let connection = snapshot.connection(
            &self.client_of(profile, id).await,
            &profile.provider_id,
            id,
            profile.setup_network.as_ref(),
        )?;
        self.vendor_profile(name, profile, &snapshot.network, &connection)
            .await
    }

    /// The client settings to start from for this credential. One that is not
    /// stored yet, or cannot be read, has those of its channel.
    async fn client_of(&self, profile: &Bound, id: &str) -> ConnectionConfig {
        if let Some(settings) = &profile.vendor
            && let Ok(account) = self.credentials.account(id).await
            && let Ok(connection) = builtin::credential_connection(
                &profile.channel,
                &profile.provider_id,
                (!profile.base.is_empty()).then_some(profile.base.as_str()),
                settings,
                &account,
            )
        {
            return connection;
        }
        profile.connection.clone()
    }

    /// Whether credentials of this profile may need `refresh_due` on a timer.
    pub fn refreshable(&self, name: &str) -> bool {
        self.profiles.get(name).is_some_and(|p| {
            p.token_url.is_some() || (p.vendor.is_some() && builtin::renewable(&p.channel))
        })
    }

    /// Renew the credential if it is due. `false` means that this version needs
    /// no timer: the channel renews it when a request uses it, if at all.
    pub async fn refresh_due(
        &self,
        snapshot: &Snapshot,
        name: &str,
        id: &str,
    ) -> Result<bool, ManagementError> {
        let profile = self.profile(name).await?;
        if !profile.credential_ids.contains(id) {
            return Err(ManagementError::Forbidden);
        }
        if let Some(url) = &profile.token_url {
            let config = snapshot.connection(
                &profile.connection,
                &profile.provider_id,
                id,
                profile.setup_network.as_ref(),
            )?;
            let client = snapshot
                .network
                .clients
                .get(&config)
                .await
                .map_err(|_| ManagementError::Unavailable)?;
            self.credentials
                .refresh_due(id, url, client)
                .await
                .map_err(|_| ManagementError::Unavailable)?;
            return Ok(true);
        }
        let account = match self.credentials.account(id).await {
            Ok(account) => account,
            // Only a new version can repair it.
            Err(error @ (CredentialError::Invalid | CredentialError::Crypto)) => {
                tracing::warn!(credential = %id, %error, "credential cannot be renewed");
                return Ok(false);
            }
            Err(_) => return Err(ManagementError::Unavailable),
        };
        let (channel, owner) = (profile.channel.as_str(), profile.provider_id.as_str());
        if !account.keepalive(channel, owner) {
            return Ok(false);
        }
        if account.due(channel, owner, credentials::now_ms() as i64) {
            let provider = Arc::new(self.account_provider(snapshot, name, id).await?);
            self.credentials
                .vendor(id, &provider)
                .await
                .map_err(|_| ManagementError::Unavailable)?;
        }
        Ok(true)
    }

    async fn clients_for(
        &self,
        profile: &Bound,
        channel: &str,
        clients: &ClientPool,
        connection: &ConnectionConfig,
    ) -> Result<(Arc<dyn OutboundClient>, Option<Arc<dyn OutboundClient>>), ManagementError> {
        let client = clients
            .get(connection)
            .await
            .map_err(|_| ManagementError::Unavailable)?;
        let socket: Option<Arc<dyn OutboundClient>> = if profile.websocket && channel != "claude" {
            Some(
                clients
                    .get_websocket(connection)
                    .await
                    .map_err(|_| ManagementError::Unavailable)?,
            )
        } else {
            None
        };
        Ok((client, socket))
    }

    async fn vendor_profile(
        &self,
        id: &str,
        profile: &Bound,
        network: &Network,
        connection: &ConnectionConfig,
    ) -> Result<builtin::Provider, ManagementError> {
        let channel = profile.channel.as_str();
        let mut settings = profile.vendor.clone().ok_or(ManagementError::NotFound)?;
        forward(&mut settings, &network.forward_headers);
        let (client, socket) = self
            .clients_for(profile, channel, &network.clients, connection)
            .await?;
        let host = builtin::Host {
            http: Arc::new(crate::engine::vendor::Client(client)),
            socket,
            endpoints: profile.endpoints.clone(),
            cache: self.cache.clone(),
            save: Arc::new(self.credentials.clone()),
        };
        let base = (!profile.base.is_empty()).then(|| profile.base.clone());
        builtin::Provider::new(id.to_owned(), channel, base, settings, host).map_err(|e| {
            ManagementError::InvalidField {
                field: "channel".into(),
                reason: e.into(),
            }
        })
    }

    pub fn with_cache(mut self, cache: Arc<dyn crate::cache::Cache>) -> Self {
        self.cache = cache;
        self
    }

    /// Record the limits vendors report. Without a store, exhausted accounts
    /// and the paid-usage policy have no effect on scheduling.
    pub fn with_store(mut self, store: crate::store::Store) -> Self {
        self.observer = Arc::new(Observer::new(store));
        self
    }

    /// Each profile owns `credential_ids`, or the
    /// credential named after it. A credential belongs to one profile only.
    pub fn new(
        credentials: Credentials,
        profiles: BTreeMap<String, Profile>,
    ) -> Result<Self, &'static str> {
        let mut owned = HashSet::new();
        let mut bound = BTreeMap::new();
        for (name, profile) in profiles {
            let endpoints = endpoints::compile(&profile.endpoints).map_err(|(_, reason)| reason)?;
            let profile = Bound::compile(&name, profile, endpoints)?;
            if !profile
                .credential_ids
                .iter()
                .all(|id| owned.insert(id.clone()))
            {
                return Err("a credential is bound to more than one profile");
            }
            bound.insert(name, Arc::new(profile));
        }
        Ok(Self {
            credentials,
            profiles: profiles::Registry::new(bound),
            defaults: Network::default(),
            observer: Default::default(),
            cache: Arc::new(crate::cache::MemoryCache::default()),
        })
    }
}

impl Bound {
    fn compile(
        name: &str,
        profile: Profile,
        endpoints: builtin::Endpoints,
    ) -> Result<Self, &'static str> {
        let vendor = profile.uses_vendor();
        validate_channel(&profile.channel, profile.openai_api)?;
        if !profile.base_url.is_empty() || !vendor || profile.channel == "custom" {
            trusted(&profile.base_url)?;
        }
        if let Some(settings) = &profile.channel_config {
            profiles::destinations(settings).map_err(|_|"channel URLs must use HTTPS or loopback HTTP without embedded credentials, queries or fragments")?;
        }
        if !vendor && profile.channel_config.is_some() {
            return Err("channel_config requires a vendor channel");
        }
        if vendor && profile.token_url.is_some() {
            return Err("vendor channels manage their own credential refresh");
        }
        if let Some(url) = &profile.token_url {
            trusted(url)?;
        }
        let base = profile.base_url.trim_end_matches('/');
        let base = if vendor {
            base.to_owned()
        } else {
            base.strip_suffix("/v1beta")
                .or_else(|| base.strip_suffix("/v1"))
                .unwrap_or(base)
                .to_owned()
        };
        let mut credential_ids: HashSet<String> = profile.credential_ids.into_iter().collect();
        if credential_ids.is_empty() {
            credential_ids.insert(name.to_owned());
        }

        let connection = if vendor {
            builtin::connection_config(&profile.channel)?
        } else {
            ConnectionConfig::default()
        };
        let profile = Bound {
            revision: 0,
            provider_id: name.to_owned(),
            connection,
            channel: profile.channel,
            vendor: vendor
                .then(|| serde_json::Value::Object(profile.channel_config.unwrap_or_default())),
            base,
            endpoint_urls: profile.endpoints,
            endpoints: Arc::new(endpoints),
            openai_api: profile.openai_api,
            websocket: profile.websocket,
            token_url: profile.token_url,
            setup_network: profile.setup_network,
            credential_ids,
            services: profile.services,
        };
        Ok(profile)
    }

    /// Points the request at its configured endpoint and returns the origin.
    fn endpoint(&self, target: &Target, request: &mut Request) -> Result<Option<String>, Failure> {
        let stream = || wire::streams(target.operation) && builtin::streaming(request);
        let endpoint = self.endpoints.resolve(target, stream, &request.path)?;
        Ok(endpoint.map(|endpoint| {
            let (origin, path) = endpoint.split();
            request.path = path.to_owned();
            origin.to_owned()
        }))
    }

    fn socket_endpoint(
        &self,
        target: &Target,
        request: &mut Handshake,
    ) -> Result<Option<String>, Failure> {
        let endpoint = self.endpoints.resolve(target, || false, &request.path)?;
        Ok(endpoint.map(|mut endpoint| {
            endpoint.join(&request.path);
            let (origin, path) = endpoint.split();
            request.path = path.to_owned();
            origin.to_owned()
        }))
    }
}

impl EndpointFactory for Channels {
    fn network<'a>(
        &'a self,
        document: &'a Document,
        previous: Option<&'a Snapshot>,
    ) -> BoxFuture<'a, Result<Arc<Network>, ManagementError>> {
        Box::pin(Network::compile(document, previous, &self.credentials))
    }

    fn discard<'a>(
        &'a self,
        previous: Option<&'a Document>,
        document: &'a Document,
    ) -> BoxFuture<'a, Result<(), ManagementError>> {
        Box::pin(async move {
            self.discard_profiles(previous, document).await?;
            self.credentials.discard_removed(previous, document).await?;
            self.credentials.discard_proxies(previous, document).await
        })
    }

    fn normalize<'a>(
        &'a self,
        document: &'a mut Document,
    ) -> BoxFuture<'a, Result<(), ManagementError>> {
        Box::pin(async move {
            for provider in &mut document.providers {
                if provider.operation_routes.is_none() {
                    provider.operation_routes = self.legacy_routes(provider).await?;
                }
            }
            Ok(())
        })
    }

    fn build<'a>(
        &'a self,
        provider: &'a Provider,
    ) -> BoxFuture<'a, Result<Arc<dyn Endpoint>, ManagementError>> {
        self.configured(provider, &self.defaults)
    }

    fn configured<'a>(
        &'a self,
        provider: &'a Provider,
        network: &'a Network,
    ) -> BoxFuture<'a, Result<Arc<dyn Endpoint>, ManagementError>> {
        Box::pin(async move {
            let invalid = |field: &str, reason: &str| ManagementError::InvalidField {
                field: format!("providers.{}.{field}", provider.id),
                reason: reason.to_owned(),
            };
            let channel = provider.channel.as_str();
            let name = provider
                .profile
                .as_ref()
                .ok_or_else(|| invalid("profile", "a profile is required"))?;
            let profile = self.profile(name).await.map_err(|e| {
                if matches!(e, ManagementError::NotFound) {
                    invalid("profile", "unknown profile")
                } else {
                    e
                }
            })?;
            if profile.provider_id != provider.id || profile.channel != channel {
                return Err(invalid(
                    "channel",
                    "connection belongs to a different provider or channel type",
                ));
            }
            if !provider
                .credentials
                .iter()
                .all(|credential| profile.credential_ids.contains(&credential.id))
            {
                return Err(invalid(
                    "credentials",
                    "credential is not permitted for this profile",
                ));
            }
            self.bind_network(provider, profile, network).await
        })
    }
}

#[derive(Clone)]
struct Auth {
    credentials: Credentials,
    profile: Arc<Bound>,
}

impl Auth {
    async fn resolve(
        &self,
        credential_id: &str,
        client: &Arc<dyn OutboundClient>,
    ) -> Result<(String, bool), Failure> {
        if !self.profile.credential_ids.contains(credential_id) {
            return Err(Failure::Unavailable("credential not permitted".into()));
        }
        self.credentials
            .resolve(credential_id, self.profile.token_url.as_deref(), client)
            .await
            .map_err(|_| Failure::Unavailable("credential unavailable".into()))
    }
}

struct Standard {
    operations: &'static [Operation],
    auth: Auth,
    client: Arc<dyn OutboundClient>,
    socket: Option<Arc<dyn OutboundClient>>,
}

impl Endpoint for Standard {
    fn operations(&self, _: Option<&str>) -> &[Operation] {
        self.operations
    }

    fn prepare(
        &self,
        target: &Target,
        mut request: Request,
        log: Option<Capture>,
    ) -> Result<BoxFuture<'static, Result<Response, Failure>>, Failure> {
        let (auth, client, target) = (self.auth.clone(), self.client.clone(), target.clone());
        Ok(Box::pin(async move {
            let (secret, oauth) = auth.resolve(&target.credential_id, &client).await?;
            wire::prepare(&target, &mut request, &secret, oauth).await?;
            let endpoint = auth.profile.endpoint(&target, &mut request)?;
            let base = endpoint.as_deref().unwrap_or(&auth.profile.base);
            if let Some(c) = &log {
                c.request(base, &mut request);
            }
            match client.send(base, request).await {
                Ok(mut response) => {
                    detect_events(target.operation, &mut response).await;

                    if let Some(c) = log {
                        c.response(&mut response);
                    }
                    Ok(response)
                }
                Err(e) => {
                    if let Some(c) = log {
                        c.fail(&e);
                    }
                    Err(Failure::Transport("upstream request failed".into()))
                }
            }
        }))
    }

    fn supports_socket(&self) -> bool {
        self.socket.is_some()
    }

    fn handshake(
        &self,
        target: &Target,
        mut request: Handshake,
        log: Option<Capture>,
    ) -> Result<BoxFuture<'static, Result<Connection, Failure>>, Failure> {
        let client = self
            .socket
            .clone()
            .ok_or_else(|| Failure::InvalidResponse("websocket unavailable".into()))?;
        let (auth, target) = (self.auth.clone(), target.clone());
        Ok(Box::pin(async move {
            let (secret, oauth) = auth.resolve(&target.credential_id, &client).await?;
            wire::handshake(&target, &mut request, &secret, oauth)?;
            let endpoint = auth.profile.socket_endpoint(&target, &mut request)?;
            let base = endpoint.as_deref().unwrap_or(&auth.profile.base);
            if let Some(c) = &log {
                c.request_head(base, &request);
            }
            let ws_base = match base.strip_prefix("https://") {
                Some(rest) => format!("wss://{rest}"),
                None => match base.strip_prefix("http://") {
                    Some(rest) => format!("ws://{rest}"),
                    None => base.to_owned(),
                },
            };
            match client.connect(&ws_base, request).await {
                Ok(client::Connection::Connected { handshake, socket }) => {
                    let socket = if let Some(c) = log {
                        c.response_head(&handshake);
                        c.socket(socket)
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
                Ok(client::Connection::Rejected(mut response)) => {
                    if let Some(c) = log {
                        c.response(&mut response);
                    }
                    Err(Failure::Rejected(response.status))
                }
                Err(e) => {
                    if let Some(c) = log {
                        c.fail(&e);
                    }
                    Err(Failure::Transport("upstream websocket failed".into()))
                }
            }
        }))
    }
}

pub(crate) async fn detect_events(operation: Operation, response: &mut Response) {
    use crate::protocol::HttpOperation;
    use crate::protocol::operation::openai::Responses;
    use crate::transport::Body;
    use futures_util::StreamExt;
    use futures_util::stream;
    use http::header;
    use std::mem;

    if response.headers.contains_key(header::CONTENT_ENCODING)
        || !response.status.is_success()
        || operation != Responses::OPERATION
    {
        return;
    }
    // Some Responses gateways label SSE as plain text. Require an event
    // prefix before changing the type, and leave explicit JSON alone.
    if let Some(value) = response.headers.get(header::CONTENT_TYPE) {
        let mime = value
            .as_bytes()
            .split(|&b| b == b';')
            .next()
            .unwrap_or_default();
        if !mime.trim_ascii().eq_ignore_ascii_case(b"text/plain") {
            return;
        }
    }
    let Body::Stream(ref mut incoming) = response.body else {
        return;
    };
    let orig = mem::replace(incoming, Box::pin(stream::empty()));
    let mut chunks: Vec<Result<bytes::Bytes, crate::transport::StreamError>> = Vec::new();
    let mut peeked = bytes::BytesMut::new();
    let mut is_sse = false;
    let mut rest = orig.fuse();
    while chunks.len() < 12 && peeked.len() < 32 {
        match rest.next().await {
            None => break,
            Some(Err(e)) => {
                chunks.push(Err(e));
                break;
            }
            Some(Ok(b)) => {
                let take = b.len().min(32 - peeked.len());
                peeked.extend_from_slice(&b[..take]);
                chunks.push(Ok(b));
                let trimmed = peeked.trim_ascii_start();
                const FIELDS: [&[u8]; 5] = [b"data:", b"event:", b"id:", b"retry:", b":"];
                if FIELDS.iter().any(|field| trimmed.starts_with(field)) {
                    is_sse = true;
                    break;
                }
                // Stop once no event field can match, so JSON is not held back.
                if !FIELDS.iter().any(|field| field.starts_with(trimmed)) {
                    break;
                }
            }
        }
    }
    let chain = Box::pin(stream::iter(chunks).chain(rest));
    response.body = Body::Stream(chain);
    if is_sse {
        response.headers.insert(
            header::CONTENT_TYPE,
            http::HeaderValue::from_static("text/event-stream"),
        );
    }
}
