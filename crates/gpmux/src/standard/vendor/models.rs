//! The models a vendor lists for one account, for the operator to pick from.
use crate::{
    channel::{
        Failure, Target,
        builtin::{Endpoints, Host, Provider},
    },
    client::{ClientFuture, Error as ClientError, OutboundClient},
    config::Manager,
    management::ManagementError,
    protocol::{
        Dialect, HttpOperation, Operation,
        openai::models::Model,
        operation::{claude, gemini, openai},
    },
    standard::{Auth, Bound, Channels, wire},
    store::Facts,
    transport::{Body, Request, Response, StreamError},
};
use bytes::{Bytes, BytesMut};
use futures_util::TryStreamExt;
use http::{HeaderMap, HeaderValue, Method};
use serde::Serialize;
use serde_json::Value;
use std::{collections::HashSet, sync::Arc, time::Duration};

/// Covers a credential refresh and every request a channel needs for its list.
const TIMEOUT: Duration = Duration::from_secs(30);
const MAX_BODY: usize = 8 * 1024 * 1024;
const MAX_NAME: usize = 256;
/// Bounds a vendor that keeps sending cursors.
const MAX_PAGES: usize = 20;

#[derive(Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct VendorModel {
    /// The name that requests to this vendor use.
    pub id: String,
    /// The vendor's display name if it differs from the ID.
    pub label: Option<String>,
    #[serde(skip)]
    #[cfg_attr(feature = "ts", ts(skip))]
    facts: Facts,
}

#[derive(Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct VendorModels {
    pub models: Vec<VendorModel>,
    pub next_cursor: Option<String>,
}

fn invalid(field: &str, reason: impl Into<String>) -> ManagementError {
    ManagementError::InvalidField {
        field: field.into(),
        reason: reason.into(),
    }
}

fn failed(failure: Failure) -> ManagementError {
    match failure {
        Failure::Rejected(status) => rejected(status),
        _ => ManagementError::Unavailable,
    }
}

fn rejected(status: http::StatusCode) -> ManagementError {
    invalid(
        "models",
        format!("the vendor answered HTTP {}", status.as_u16()),
    )
}

impl Channels {
    /// Asks the vendor for one page of its model list with this credential.
    pub async fn models(
        &self,
        manager: &Manager,
        name: &str,
        id: &str,
        cursor: Option<&str>,
    ) -> Result<VendorModels, ManagementError> {
        let profile = self.profile(name).await?;
        if !profile.credential_ids.contains(id) {
            return Err(ManagementError::Forbidden);
        }
        let snapshot = manager.snapshot();
        if snapshot.accounting.credential_policy(id).disabled {
            return Err(ManagementError::Conflict {
                reason: "the account is disabled".into(),
            });
        }
        let channel = profile.channel.as_str();
        let mut page = tokio::time::timeout(
            TIMEOUT,
            self.list(&snapshot, &profile, channel, name, id, cursor),
        )
        .await
        .map_err(|_| ManagementError::Unavailable)??;
        let facts: Vec<_> = page
            .models
            .iter_mut()
            .map(|model| (model.id.clone(), std::mem::take(&mut model.facts)))
            .filter(|(_, facts)| !facts.is_empty())
            .collect();
        let store = manager.store();
        if let Err(error) = store.save_vendor_facts(&profile.provider_id, &facts).await {
            tracing::warn!(provider = %profile.provider_id, %error, "cannot store model metadata");
        }
        Ok(page)
    }

    /// Publishes models that the vendors of these providers newly list. Entries
    /// of the operator are kept as they are.
    pub async fn sync_models(&self, manager: &Manager, providers: &[String]) {
        let snapshot = manager.snapshot();
        let mut listed = Vec::new();
        for provider in &snapshot.document.providers {
            if !providers.contains(&provider.id) {
                continue;
            }
            let Some(profile) = provider.profile.as_deref() else {
                continue;
            };
            for credential in &provider.credentials {
                match self.every_model(manager, profile, &credential.id).await {
                    Ok(models) => {
                        listed.push((provider.id.clone(), profile.to_owned(), models));
                        break;
                    }
                    Err(error) => tracing::warn!(
                        provider = %provider.id, credential = %credential.id, %error,
                        "model sync cannot list models"
                    ),
                }
            }
        }
        for _ in 0..3 {
            let snapshot = manager.snapshot();
            let mut document = snapshot.document.clone();
            let mut added = 0;
            for (id, profile, models) in &listed {
                // The operator may have changed the provider during the request.
                if let Some(provider) = document
                    .providers
                    .iter_mut()
                    .find(|p| p.id == *id && p.sync_models && p.profile.as_ref() == Some(profile))
                {
                    added += add_models(provider, models);
                }
            }
            if added == 0 {
                return;
            }
            let reason = format!("model sync added {added} models");
            match manager
                .publish(snapshot.revision, document, "system", &reason)
                .await
            {
                Ok(revision) => {
                    tracing::info!(revision, added, "model sync published new models");
                    return;
                }
                Err(ManagementError::Conflict { .. }) => {
                    let _ = manager.refresh().await;
                }
                Err(error) => {
                    tracing::warn!(%error, "model sync cannot publish");
                    return;
                }
            }
        }
    }

    async fn every_model(
        &self,
        manager: &Manager,
        profile: &str,
        credential: &str,
    ) -> Result<Vec<String>, ManagementError> {
        let mut models = Vec::new();
        let mut cursor = None;
        for _ in 0..MAX_PAGES {
            let page = self
                .models(manager, profile, credential, cursor.as_deref())
                .await?;
            models.extend(page.models.into_iter().map(|model| model.id));
            cursor = page.next_cursor;
            if cursor.is_none() {
                break;
            }
        }
        Ok(models)
    }

    async fn list(
        &self,
        snapshot: &crate::config::Snapshot,
        profile: &Arc<Bound>,
        channel: &str,
        name: &str,
        id: &str,
        cursor: Option<&str>,
    ) -> Result<VendorModels, ManagementError> {
        let (client, _) = self
            .clients_for(
                profile,
                channel,
                &snapshot.network.clients,
                &snapshot.connection(
                    &profile.connection,
                    &profile.provider_id,
                    id,
                    profile.setup_network.as_ref(),
                )?,
            )
            .await?;
        let client: Arc<dyn OutboundClient> = Arc::new(Bounded(client));
        let auth = Auth {
            credentials: self.credentials.clone(),
            profile: profile.clone(),
        };
        let target = |operation| Target {
            provider: name.into(),
            credential_id: id.into(),
            model: None,
            operation,
        };
        let (dialect, response) = if let Some(settings) = &profile.vendor {
            let host = Host {
                http: client,
                socket: None,
                endpoints: profile.endpoints.clone(),
                cache: self.cache.clone(),
                save: Arc::new(self.credentials.clone()),
            };
            let base = (!profile.base.is_empty()).then(|| profile.base.clone());
            let provider = Provider::new(name.into(), channel, base, settings.clone(), host)
                .map_err(|reason| invalid("channel", reason))?;
            let operation = operation(&provider, channel, &profile.endpoints)
                .ok_or_else(|| invalid("channel", "the channel has no model list"))?;
            let provider = Arc::new(provider);
            let account = auth.account(&provider, id).await.map_err(failed)?;
            let request = request(operation.dialect(), channel, cursor);
            let response = provider
                .send(account, &target(operation), request)
                .await
                .map_err(failed)?;
            (operation.dialect(), response)
        } else {
            let operation = match channel {
                "claude" => claude::ListModels::OPERATION,
                "gemini" => gemini::ListModels::OPERATION,
                _ => openai::ListModels::OPERATION,
            };
            let (secret, oauth) = auth.resolve(id, &client).await.map_err(failed)?;
            let mut request = request(operation.dialect(), channel, cursor);
            let target = target(operation);
            wire::prepare(&target, &mut request, &secret, oauth)
                .await
                .map_err(failed)?;
            let endpoint = profile.endpoint(&target, &mut request).map_err(failed)?;
            let response = client
                .send(endpoint.as_deref().unwrap_or(&profile.base), request)
                .await
                .map_err(|_| ManagementError::Unavailable)?;
            (operation.dialect(), response)
        };
        if !response.status.is_success() {
            return Err(rejected(response.status));
        }
        let body = read(response.body)
            .await
            .map_err(|_| ManagementError::Unavailable)?;
        let document: Value = serde_json::from_slice(&body)
            .map_err(|_| invalid("models", "the vendor's reply is not a model list"))?;
        parse(dialect, &document, cursor)
            .ok_or_else(|| invalid("models", "the vendor's reply is not a model list"))
    }
}

fn add_models(provider: &mut crate::config::Provider, listed: &[String]) -> usize {
    let served: HashSet<String> = provider.upstream_models().cloned().collect();
    let before = provider.models.len();
    for model in listed.iter().filter(|model| !served.contains(*model)) {
        provider
            .models
            .entry(model.clone())
            .or_insert_with(|| model.clone());
    }
    provider.models.len() - before
}

fn operation(provider: &Provider, channel: &str, endpoints: &Endpoints) -> Option<Operation> {
    let (openai, claude, gemini) = (
        openai::ListModels::OPERATION,
        claude::ListModels::OPERATION,
        gemini::ListModels::OPERATION,
    );
    // AI Studio's OpenAI list has neither pages nor display names.
    let order = match channel {
        "aistudio" => [gemini, openai, claude],
        _ => [openai, claude, gemini],
    };
    order
        .into_iter()
        .filter(|operation| provider.supports(*operation, None, false))
        // Prefer the list that the operator gave a URL.
        .min_by_key(|operation| !endpoints.contains(*operation))
        .or_else(|| {
            // `openai_chat` names a generation API; its servers list models
            // the OpenAI way.
            let chat = openai::ChatCompletion::OPERATION;
            (channel == "custom" && provider.supports(chat, None, false)).then_some(openai)
        })
}

fn request(dialect: Dialect, channel: &str, cursor: Option<&str>) -> Request {
    let (path, size, after) = match dialect {
        Dialect::Gemini => ("/v1beta/models", "pageSize", "pageToken"),
        Dialect::Claude => ("/v1/models", "limit", "after_id"),
        _ => ("/v1/models", "limit", "after"),
    };
    let mut query = form_urlencoded::Serializer::new(String::new());
    // These APIs send only 20 or 50 models by default and allow 1000.
    if matches!(channel, "claude" | "claudeapi" | "gemini" | "aistudio") {
        query.append_pair(size, "1000");
    }
    if let Some(cursor) = cursor {
        query.append_pair(after, cursor);
    }
    let mut headers = HeaderMap::new();
    if dialect == Dialect::Claude {
        headers.insert("anthropic-version", HeaderValue::from_static("2023-06-01"));
    }
    Request {
        method: Method::GET,
        path: path.into(),
        query: Some(query.finish()).filter(|query| !query.is_empty()),
        headers,
        body: Body::Complete(Bytes::new()),
    }
}

/// Compatible servers leave out fields that the protocol types require, so
/// read only the names and the cursor.
fn parse(dialect: Dialect, document: &Value, cursor: Option<&str>) -> Option<VendorModels> {
    let text = |name: &str| document.get(name).and_then(Value::as_str);
    let gemini = dialect == Dialect::Gemini;
    let (items, next) = if gemini {
        let next = text("nextPageToken").filter(|token| !token.is_empty());
        // Google leaves out an empty list.
        let items = match document.get("models") {
            None if document.is_object() => &[],
            items => items?.as_array()?.as_slice(),
        };
        (items, next)
    } else {
        let more = document.get("has_more").and_then(Value::as_bool) == Some(true);
        let items = document.get("data").unwrap_or(document).as_array()?;
        (items.as_slice(), text("last_id").filter(|_| more))
    };
    let mut seen = HashSet::new();
    let models = items
        .iter()
        .filter_map(|item| {
            let text = |name: &str| item.get(name).and_then(Value::as_str).map(str::trim);
            let id = if gemini {
                let name = text("name")?;
                name.strip_prefix("models/").unwrap_or(name)
            } else {
                text("id")?
            };
            if !printable(id) || !seen.insert(id) {
                return None;
            }
            let label = ["display_name", "displayName", "name"]
                .into_iter()
                .filter(|field| !(gemini && *field == "name"))
                .find_map(text)
                .filter(|label| *label != id && printable(label));
            Some(VendorModel {
                id: id.into(),
                label: label.map(str::to_owned),
                facts: facts(dialect, item),
            })
        })
        .collect();
    Some(VendorModels {
        models,
        next_cursor: next.filter(|next| Some(*next) != cursor).map(str::to_owned),
    })
}

/// The fields of the OpenAI model type, filled from what other lists call them.
fn facts(dialect: Dialect, item: &Value) -> Facts {
    let mut declared = item.as_object().cloned().unwrap_or_default();
    declared.insert("id".into(), "".into());
    declared.insert("object".into(), "model".into());
    let mut facts = Facts::new();
    if let Ok(mut model) = serde_json::from_value::<Model>(Value::Object(declared)) {
        model.rest.clear();
        if let Ok(Value::Object(fields)) = serde_json::to_value(model) {
            facts = fields;
        }
    }
    for field in ["id", "slug", "object", "created", "owned_by"] {
        facts.remove(field);
    }
    for (name, pointers) in [
        ("display_name", &["/display_name", "/displayName"][..]),
        ("description", &["/description"]),
        (
            "context_window",
            &[
                "/context_window",
                "/context_length",
                "/max_input_tokens",
                "/inputTokenLimit",
            ],
        ),
        (
            "max_output_tokens",
            &[
                "/max_output_tokens",
                "/max_tokens",
                "/outputTokenLimit",
                "/top_provider/max_completion_tokens",
            ],
        ),
        ("thinking_supported", &["/thinking_supported", "/thinking"]),
        (
            "input_modalities",
            &["/input_modalities", "/architecture/input_modalities"],
        ),
        (
            "output_modalities",
            &["/output_modalities", "/architecture/output_modalities"],
        ),
        ("supported_parameters", &["/supported_parameters"]),
        ("reasoning_levels", &["/reasoning_levels"]),
        ("service_tiers", &["/service_tiers"]),
        (
            "generation_methods",
            &["/generation_methods", "/supportedGenerationMethods"],
        ),
    ] {
        let mut found = pointers.iter().filter_map(|pointer| item.pointer(pointer));
        if let Some(value) = found.find(|value| !value.is_null()) {
            facts.insert(name.into(), value.clone());
        }
    }
    let extra: &[(&str, &str)] = match dialect {
        Dialect::Claude => &[
            ("created_at", "created_at"),
            ("capabilities", "capabilities"),
        ],
        Dialect::Gemini => &[("baseModelId", "base_model_id"), ("version", "version")],
        _ => &[("name", "display_name")],
    };
    for (from, to) in extra {
        if let Some(value) = item.get(from).filter(|value| !value.is_null()) {
            facts.entry(*to).or_insert_with(|| value.clone());
        }
    }
    facts.retain(|_, value| !value.is_null());
    facts
}

/// Rejects control characters and those that reorder or hide text.
fn printable(name: &str) -> bool {
    (1..=MAX_NAME).contains(&name.len())
        && !name.chars().any(|c| {
            c.is_control()
                || matches!(c, '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}')
        })
}

/// Channels read whole replies while they build their list, so the limit
/// applies to each reply on the wire.
struct Bounded(Arc<dyn OutboundClient>);

impl OutboundClient for Bounded {
    fn send<'a>(&'a self, endpoint: &'a str, request: Request) -> ClientFuture<'a, Response> {
        Box::pin(async move {
            let mut response = self.0.send(endpoint, request).await?;
            response.body = Body::Complete(read(response.body).await?);
            Ok(response)
        })
    }
}

async fn read(body: Body) -> Result<Bytes, ClientError> {
    let mut stream = match body {
        Body::Complete(bytes) => return Ok(bytes),
        Body::Stream(stream) => stream,
    };
    let mut bytes = BytesMut::new();
    while let Some(part) = stream.try_next().await.map_err(transport)? {
        if part.len() > MAX_BODY - bytes.len() {
            return Err(transport(StreamError::Upstream(
                "the reply is too large".into(),
            )));
        }
        bytes.extend_from_slice(&part);
    }
    Ok(bytes.freeze())
}

fn transport(error: StreamError) -> ClientError {
    ClientError::Transport(Box::new(error))
}
