//! Operation rules and per-method URLs of the providers.
//!
//! What v5 cannot do as told is disabled. The automatic route could send a
//! request, and the credential with it, to a place the operator ruled out.
use super::{document::Data, report::Report};
use gyrcora::{
    config::{self, OperationRoute},
    convert::Converter,
    engine::execution::Endpoint,
    protocol::{
        Operation, OperationKind, Transport,
        operation::{DuplexOperation, HttpOperation, claude as c, gemini as g, openai as o},
    },
    standard::{Channels, Credentials, Profile, operation_key},
};
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};

const RULES: &str = "operation_rules";
const ENDPOINTS: &str = "operation_endpoints";
const STREAM: &str = "stream_generate_content";
const SOCKET: Operation = o::ResponsesWebSocket::OPERATION;
/// Calls of a Responses connection run as this when they do not use a socket.
const BRIDGE: Variant = (o::Responses::OPERATION, true);

/// An operation, and whether its reply is a stream if it has both forms.
type Variant = (Operation, bool);
type Routes = BTreeMap<String, OperationRoute>;

/// v4 operation and dialect. Streamed generation has the rows of the buffered.
static OPERATIONS: &[(&str, &str, Operation)] = &[
    ("generate_content", "openai", o::Responses::OPERATION),
    (
        "generate_content",
        "openai_chat",
        o::ChatCompletion::OPERATION,
    ),
    ("generate_content", "openai_responses_websocket", SOCKET),
    ("generate_content", "claude", c::Messages::OPERATION),
    ("generate_content", "gemini", g::GenerateContent::OPERATION),
    (
        "generate_content",
        "gemini_interactions",
        g::CreateInteraction::OPERATION,
    ),
    (
        "retrieve_interaction",
        "gemini_interactions",
        g::RetrieveInteraction::OPERATION,
    ),
    (
        "cancel_interaction",
        "gemini_interactions",
        g::CancelInteraction::OPERATION,
    ),
    (
        "delete_interaction",
        "gemini_interactions",
        g::DeleteInteraction::OPERATION,
    ),
    ("list_models", "openai", o::ListModels::OPERATION),
    ("list_models", "claude", c::ListModels::OPERATION),
    ("list_models", "gemini", g::ListModels::OPERATION),
    ("get_model", "openai", o::GetModel::OPERATION),
    ("get_model", "claude", c::GetModel::OPERATION),
    ("get_model", "gemini", g::GetModel::OPERATION),
    ("count_tokens", "openai", o::CountTokens::OPERATION),
    ("count_tokens", "claude", c::CountTokens::OPERATION),
    ("count_tokens", "gemini", g::CountTokens::OPERATION),
    (
        "create_moderation",
        "openai",
        o::CreateModeration::OPERATION,
    ),
    ("create_decision", "openai", o::CreateDecision::OPERATION),
    ("create_decision", "gemini", g::CreateDecision::OPERATION),
    ("compact_content", "openai", o::Compact::OPERATION),
    ("summarize_memory", "openai", o::SummarizeMemory::OPERATION),
    (
        "create_conversation",
        "openai",
        o::CreateConversation::OPERATION,
    ),
    ("create_embedding", "openai", o::CreateEmbedding::OPERATION),
    ("create_embedding", "gemini", g::EmbedContent::OPERATION),
    (
        "batch_create_embedding",
        "gemini",
        g::BatchEmbedContents::OPERATION,
    ),
    ("rerank", "openai", o::Rerank::OPERATION),
    ("web_search", "openai", o::WebSearch::OPERATION),
    ("create_image", "openai", o::CreateImage::OPERATION),
    ("edit_image", "openai", o::EditImage::OPERATION),
    ("create_speech", "openai", o::CreateSpeech::OPERATION),
    (
        "create_transcription",
        "openai",
        o::CreateTranscription::OPERATION,
    ),
    (
        "create_translation",
        "openai",
        o::CreateTranslation::OPERATION,
    ),
    ("create_file", "openai", o::UploadFile::OPERATION),
    ("create_file", "claude", c::UploadFile::OPERATION),
    ("create_file", "gemini", g::UploadFile::OPERATION),
    ("list_files", "openai", o::ListFiles::OPERATION),
    ("list_files", "claude", c::ListFiles::OPERATION),
    ("list_files", "gemini", g::ListFiles::OPERATION),
    ("retrieve_file", "openai", o::RetrieveFile::OPERATION),
    ("retrieve_file", "claude", c::RetrieveFile::OPERATION),
    ("retrieve_file", "gemini", g::RetrieveFile::OPERATION),
    (
        "retrieve_file_content",
        "openai",
        o::RetrieveFileContent::OPERATION,
    ),
    (
        "retrieve_file_content",
        "claude",
        c::RetrieveFileContent::OPERATION,
    ),
    (
        "retrieve_file_content",
        "gemini",
        g::RetrieveFileContent::OPERATION,
    ),
    ("delete_file", "openai", o::DeleteFile::OPERATION),
    ("delete_file", "claude", c::DeleteFile::OPERATION),
    ("delete_file", "gemini", g::DeleteFile::OPERATION),
    ("create_video", "openai", o::CreateVideo::OPERATION),
    ("create_video", "gemini", g::PredictLongRunning::OPERATION),
    ("retrieve_video", "openai", o::RetrieveVideo::OPERATION),
    (
        "retrieve_video",
        "gemini",
        g::FetchVideoOperation::OPERATION,
    ),
    ("list_videos", "openai", o::ListVideos::OPERATION),
    ("delete_video", "openai", o::DeleteVideo::OPERATION),
    (
        "download_video_content",
        "openai",
        o::DownloadVideoContent::OPERATION,
    ),
    (
        "download_video_content",
        "gemini",
        g::DownloadVideoContent::OPERATION,
    ),
    ("create_voice", "openai", o::CreateVoice::OPERATION),
    (
        "create_realtime_call",
        "openai",
        o::CreateRealtimeCall::OPERATION,
    ),
    (
        "create_realtime_client_secret",
        "openai",
        o::CreateRealtimeClientSecret::OPERATION,
    ),
    (
        "hangup_realtime_call",
        "openai",
        o::HangupRealtimeCall::OPERATION,
    ),
    ("connect_realtime", "openai", o::Realtime::OPERATION),
    ("connect_realtime", "gemini", g::Live::OPERATION),
    (
        "create_live_session",
        "openai",
        o::CreateLiveSession::OPERATION,
    ),
    (
        "hangup_live_session",
        "openai",
        o::HangupLiveSession::OPERATION,
    ),
    ("connect_live", "openai", o::Live::OPERATION),
];

pub fn streams(operation: Operation) -> bool {
    operation.transport() == Transport::Http
        && matches!(
            operation.kind(),
            OperationKind::GenerateContent | OperationKind::CreateInteraction
        )
}

/// Every dialect in which v4 had this kind of operation.
pub fn dialects(kind: &str) -> BTreeSet<&'static str> {
    let rows = OPERATIONS
        .iter()
        .filter(|row| row.2.kind().as_str() == kind);
    rows.map(|row| row.2.dialect().as_str()).collect()
}

/// The dialects of a v4 operation.
fn variants(operation: &str) -> impl Iterator<Item = (&'static str, Variant)> {
    let stream = operation == STREAM;
    let name = if stream {
        "generate_content"
    } else {
        operation
    };
    OPERATIONS
        .iter()
        .filter(move |row| row.0 == name)
        .map(move |&(_, dialect, op)| (dialect, (op, stream && streams(op))))
}

pub fn find(operation: &str, dialect: &str) -> Option<Variant> {
    variants(operation)
        .find(|(name, _)| *name == dialect)
        .map(|(_, variant)| variant)
}

fn key((operation, stream): Variant) -> String {
    operation_key(operation, stream)
}

fn parse(name: &str) -> Option<Variant> {
    OPERATIONS
        .iter()
        .flat_map(|row| [(row.2, false), (row.2, true)])
        .find(|variant| key(*variant) == name)
}

/// The gateway answers these from its own catalog.
fn cataloged(operation: Operation) -> bool {
    matches!(
        operation.kind(),
        OperationKind::ListModels | OperationKind::GetModel
    )
}

fn counts(operation: Operation) -> bool {
    operation.kind() == OperationKind::CountTokens
}

#[derive(Deserialize)]
#[serde(tag = "implementation", rename_all = "snake_case")]
enum Mapping {
    Passthrough,
    TransformTo { target: Key },
    Local,
    Unsupported,
}

#[derive(Deserialize)]
struct Key {
    operation: String,
    dialect: String,
}

type Converted = Result<Option<OperationRoute>, &'static str>;

/// None leaves the choice to v5, which makes the same one.
fn route(source: Variant, mapping: &Mapping) -> Converted {
    let target = match mapping {
        Mapping::Unsupported => return Ok(Some(OperationRoute::Disabled)),
        _ if cataloged(source.0) => return Ok(None),
        Mapping::Passthrough => return Ok(Some(OperationRoute::Native)),
        Mapping::Local if counts(source.0) => return Ok(Some(OperationRoute::Local)),
        Mapping::Local => return Err("the gateway cannot answer it"),
        Mapping::TransformTo { target } => {
            find(&target.operation, &target.dialect).ok_or("its target is unknown")?
        }
    };
    if source.0 == SOCKET {
        return Ok(Some(OperationRoute::Convert(key(BRIDGE))));
    }
    if source.0 == target.0 {
        return Ok(Some(OperationRoute::Native));
    }
    if Converter::fallback(source.0, &[target.0], true).is_none() {
        return Err("v5 has no such conversion");
    }
    Ok(Some(OperationRoute::Convert(key((target.0, source.1)))))
}

/// How the route differs from the mapping.
fn difference(source: Variant, mapping: &Mapping) -> Option<&'static str> {
    let Mapping::TransformTo { target } = mapping else {
        return None;
    };
    let target = find(&target.operation, &target.dialect)?;
    if source.0 == SOCKET {
        return (target.0 != BRIDGE.0).then_some(
            "runs its calls as streamed Responses calls over HTTP now, which follow their own route",
        );
    }
    (streams(source.0) && streams(target.0) && source.1 != target.1).then_some(
        "asks the upstream for the form of reply the client wants now, v4 always asked for the \
         other one",
    )
}

#[derive(Default)]
pub struct Settings {
    pub routes: Routes,
    /// URLs by operation key, for the encrypted connection.
    pub endpoints: BTreeMap<String, String>,
    /// Operations whose URL is lost. The channel's own URL is not a substitute.
    blocked: BTreeSet<String>,
}

/// By provider ID.
pub fn convert(
    data: &Data,
    vault: &Credentials,
    report: &mut Report,
) -> BTreeMap<String, Settings> {
    let mut providers: BTreeMap<String, Settings> = BTreeMap::new();
    let name = |id: &str| {
        let provider = data.providers.iter().find(|provider| provider.id == id);
        provider.map(|provider| provider.name.as_str())
    };
    for row in &data.operation_rules {
        let Some(name) = name(&row.provider_id) else {
            report.skipped(RULES, "its provider does not exist");
            continue;
        };
        if variants(&row.operation).next().is_none() {
            report.skipped(RULES, "unknown operation, ignored by v4");
            continue;
        }
        let owner = format!("provider {name}, operation rule {}", row.operation);
        let target = row.target.as_deref().unwrap_or("null");
        let routes = &mut providers.entry(row.provider_id.clone()).or_default().routes;
        let mut set = |source: Variant, route: Converted| match route {
            // Connections are opened as buffered generation, whose rule wins.
            _ if source.0 == SOCKET
                && row.operation == STREAM
                && routes.contains_key(&key(source)) => {}
            Ok(None) => {}
            Ok(Some(route)) => {
                routes.insert(key(source), route);
            }
            Err(reason) => {
                report.warn(format!("{owner}: {} is disabled, {reason}", key(source)));
                routes.insert(key(source), OperationRoute::Disabled);
            }
        };
        match row.action.as_str() {
            "deny" => {
                for (_, source) in variants(&row.operation) {
                    set(source, Ok(Some(OperationRoute::Disabled)));
                }
            }
            "routing" => {
                let mappings: Option<BTreeMap<String, Mapping>> =
                    serde_json::from_str::<Option<_>>(target)
                        .map(Option::unwrap_or_default)
                        .ok();
                for (dialect, source) in variants(&row.operation) {
                    let Some(mappings) = &mappings else {
                        set(source, Err("the rule is malformed, v4 refused these calls"));
                        continue;
                    };
                    if let Some(mapping) = mappings.get(dialect) {
                        set(source, route(source, mapping));
                    }
                }
                for (dialect, source) in variants(&row.operation) {
                    let mapping = mappings
                        .as_ref()
                        .and_then(|all| all.get(dialect))
                        .filter(|mapping| route(source, mapping).is_ok());
                    if let Some(difference) = mapping.and_then(|m| difference(source, m)) {
                        report.warn(format!("{owner}: {} {difference}", key(source)));
                    }
                }
            }
            "dialects" => {
                let native = serde_json::from_str::<Option<Vec<String>>>(target)
                    .map(Option::unwrap_or_default);
                for (dialect, source) in variants(&row.operation) {
                    let Ok(native) = &native else {
                        set(source, Err("the rule is malformed, v4 refused these calls"));
                        continue;
                    };
                    if native.is_empty() || cataloged(source.0) {
                        continue;
                    }
                    if native.iter().any(|name| name == dialect) {
                        set(source, Ok(Some(OperationRoute::Native)));
                        continue;
                    }
                    let mut targets = native.iter().filter_map(|dialect| {
                        let target = Key {
                            operation: row.operation.clone(),
                            dialect: dialect.clone(),
                        };
                        route(source, &Mapping::TransformTo { target }).ok()
                    });
                    match (targets.next(), targets.next()) {
                        (Some(route), None) => set(source, Ok(route)),
                        (None, _) => set(source, Err("no listed dialect can serve it")),
                        _ => set(
                            source,
                            Err("several listed dialects can serve it, choose one"),
                        ),
                    }
                }
            }
            _ => {
                for (_, source) in variants(&row.operation) {
                    set(source, Err("the rule is malformed, v4 refused these calls"));
                }
            }
        }
        report.migrated(RULES);
    }

    for row in &data.operation_endpoints {
        let Some(name) = name(&row.provider_id) else {
            report.skipped(ENDPOINTS, "its provider does not exist");
            continue;
        };
        if !row.enabled {
            report.skipped(ENDPOINTS, "disabled in v4");
            continue;
        }
        let Some(target) = find(&row.operation, &row.dialect) else {
            report.skipped(ENDPOINTS, "unknown operation, refused by v4");
            continue;
        };
        let socket = target.0.transport() == Transport::WebSocket;
        if socket != (row.transport == "websocket") {
            report.skipped(ENDPOINTS, "for a transport the operation does not have");
            continue;
        }
        let settings = providers.entry(row.provider_id.clone()).or_default();
        let key = key(target);
        let url = row.url.trim();
        let url = match url.strip_prefix("http") {
            Some(rest) if socket => format!("ws{rest}"),
            _ => url.to_owned(),
        };
        let usable = match settings.endpoints.get(&key) {
            Some(other) if *other != url => Err("v4 had two URLs for it"),
            _ if settings.blocked.contains(&key) => Err("v4 had two URLs for it"),
            _ => accepted(vault, &key, &url),
        };
        // The URL may hold a secret and stays out of the report.
        if let Err(reason) = usable {
            settings.endpoints.remove(&key);
            report.skipped(ENDPOINTS, "v5 cannot use the URL");
            report.warn(format!(
                "provider {name}: {key} is disabled, v5 cannot use the URL that v4 had for it: \
                 {reason}"
            ));
            settings.blocked.insert(key);
            continue;
        }
        let slashes = data
            .provider_models
            .iter()
            .any(|model| model.provider_id == row.provider_id && model.upstream_name.contains('/'));
        if slashes && url.contains("{model}") {
            report.warn(format!(
                "provider {name}: the URL of {key} contains the model. v5 writes a slash in a \
                 model name as %2F, v4 kept it"
            ));
        }
        settings.endpoints.insert(key, url);
        report.migrated(ENDPOINTS);
    }

    for (id, settings) in &mut providers {
        settings.block(name(id).unwrap_or_default(), report);
    }
    providers
}

/// Ask the code that will compile the connection.
fn accepted(vault: &Credentials, key: &str, url: &str) -> Result<(), &'static str> {
    let profile = Profile {
        channel: "claude".into(),
        base_url: "https://localhost".into(),
        endpoints: BTreeMap::from([(key.to_owned(), url.to_owned())]),
        ..Default::default()
    };
    let profiles = BTreeMap::from([("probe".to_owned(), profile)]);
    Channels::new(vault.clone(), profiles).map(drop)
}

impl Settings {
    fn block(&mut self, name: &str, report: &mut Report) {
        // A channel that only streams serves buffered calls from the same URL.
        let buffered: Vec<_> = self
            .blocked
            .iter()
            .filter_map(|key| key.strip_suffix(":stream").map(str::to_owned))
            .filter(|key| !self.blocked.contains(key))
            .collect();
        for key in buffered {
            report.warn(format!(
                "provider {name}: {key} is disabled together with its streamed form"
            ));
            self.blocked.insert(key);
        }
        for (key, route) in &mut self.routes {
            if let OperationRoute::Convert(target) = route
                && self.blocked.contains(target)
            {
                report.warn(format!(
                    "provider {name}: {key} is disabled, it was converted to {target}"
                ));
                *route = OperationRoute::Disabled;
            }
        }
        for key in &self.blocked {
            self.routes.insert(key.clone(), OperationRoute::Disabled);
        }
    }
}

/// Publishing refuses routes that the channel cannot take for any model.
pub fn settle(provider: &mut config::Provider, endpoint: &dyn Endpoint, report: &mut Report) {
    let Some(mut routes) = provider.operation_routes.take() else {
        return;
    };
    let (sockets, others): (Vec<_>, Vec<_>) = routes
        .keys()
        .filter_map(|name| Some((name.clone(), parse(name)?)))
        .partition(|(_, source)| source.0 == SOCKET);
    // A socket depends on the route of the calls it is converted to.
    for (name, source) in others.into_iter().chain(sockets) {
        let models = provider.upstream_models().map(|model| Some(model.as_str()));
        let supported = std::iter::once(None).chain(models).any(|model| {
            let channel = Channel {
                endpoint,
                model,
                routes: &routes,
            };
            channel.reaches(source)
        });
        if !supported && counts(source.0) {
            routes.insert(name, OperationRoute::Local);
            continue;
        }
        if !supported && routes.get(&name) == Some(&OperationRoute::Native) {
            // v4 sent these to the channel, which refused every one.
            routes.remove(&name);
            continue;
        }
        if !supported {
            report.warn(format!(
                "provider {}: {name} is disabled, channel {} cannot serve it the way v4 was told to",
                provider.name, provider.channel
            ));
            routes.insert(name, OperationRoute::Disabled);
        }
    }
    provider.operation_routes = Some(routes);
}

struct Channel<'a> {
    endpoint: &'a dyn Endpoint,
    model: Option<&'a str>,
    routes: &'a Routes,
}

impl Channel<'_> {
    fn serves(&self, operation: Operation, stream: bool) -> bool {
        (self.endpoint.supports_socket() || operation.transport() == Transport::Http)
            && self.endpoint.serves(self.model, operation, stream)
    }

    fn generates(&self, operation: Operation, stream: bool) -> bool {
        let collected = || {
            let requirements = self.endpoint.generation_requirements(self.model, operation);
            requirements.stream_only
        };
        self.serves(operation, stream) || !stream && collected()
    }

    fn converts(&self, source: Variant, target: Operation) -> bool {
        let served = if streams(source.0) {
            self.generates(target, source.1)
        } else {
            self.serves(target, false)
        };
        source.0 != target
            && served
            && Converter::fallback(source.0, &[target], self.endpoint.supports_socket()).is_some()
    }

    fn withheld(&self, target: Variant) -> bool {
        matches!(
            self.routes.get(&key(target)),
            Some(OperationRoute::Disabled | OperationRoute::Local | OperationRoute::Convert(_))
        )
    }

    fn reaches(&self, source: Variant) -> bool {
        match self.routes.get(&key(source)) {
            Some(OperationRoute::Disabled | OperationRoute::Local) => true,
            Some(OperationRoute::Native) => self.generates(source.0, source.1),
            Some(OperationRoute::Convert(_)) if source.0 == SOCKET => {
                self.routes.get(&key(BRIDGE)) != Some(&OperationRoute::Disabled)
                    && self.reaches(BRIDGE)
            }
            Some(OperationRoute::Convert(target)) => {
                parse(target).is_some_and(|target| self.converts(source, target.0))
            }
            None => {
                let targets = self.endpoint.operations(self.model);
                self.generates(source.0, source.1)
                    || targets.iter().any(|&target| {
                        !self.withheld((target, source.1)) && self.converts(source, target)
                    })
            }
        }
    }
}
