//! One small real request with one credential, to see if a model answers.
use super::{Runtime, Table, exchange};
use crate::{
    Call, Error, Gateway, Route,
    channel::Failure,
    config,
    engine::routing,
    protocol::{
        Dialect, HttpOperation, Operation,
        operation::{
            claude::Messages,
            gemini::GenerateContent,
            openai::{ChatCompletion, Responses},
        },
    },
    store::identity::Caller,
    transport::{Body, Request},
};
use http::{HeaderMap, HeaderValue, Method, StatusCode, header::CONTENT_TYPE};
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    num::NonZeroU32,
    sync::Arc,
    time::{Duration, Instant},
};

const TIMEOUT: Duration = Duration::from_secs(30);
const MAX_REPLY: usize = 1024 * 1024;
const MAX_TEXT: usize = 2000;
/// Many vendors have a compatible chat API beside their own, so it comes last.
const OPERATIONS: [Operation; 4] = [
    Responses::OPERATION,
    Messages::OPERATION,
    GenerateContent::OPERATION,
    ChatCompletion::OPERATION,
];

#[derive(Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct ModelTest {
    pub ok: bool,
    /// None if no answer of the vendor arrived.
    pub status: Option<u16>,
    pub latency_ms: u64,
    pub reply: Option<String>,
    pub error: Option<String>,
}

impl Runtime {
    /// The same runtime reduced to one credential, one model and one attempt.
    fn pinned(
        &self,
        provider: &config::Provider,
        credential: &str,
        model: &str,
    ) -> Result<Self, Error> {
        let id = &provider.id;
        let endpoint = self.providers.get(id).ok_or(Error::NoTarget)?;
        let mut node = self
            .router
            .providers()
            .find(|node| node.id == *id)
            .ok_or(Error::NoTarget)?
            .clone();
        node.credentials.retain(|item| item.id == credential);
        node.models = [(model.to_owned(), model.to_owned())].into();
        node.model_routes.clear();
        let (table, _) = Table::compile(
            endpoint.as_ref(),
            node.upstream_models(),
            provider.operation_routes.as_ref(),
        );
        let router = self
            .router
            .reload(routing::Config {
                providers: vec![node],
                ..Default::default()
            })
            .map_err(|_| Error::Unavailable)?;
        let mut config = self.config.clone();
        config.attempts = NonZeroU32::MIN;
        config.deadline = config.deadline.min(TIMEOUT);
        let mut runtime = Self::compiled(
            self.store.clone(),
            self.cache.clone(),
            self.accounting.clone(),
            router,
            HashMap::from([(id.clone(), endpoint.clone())]),
            HashMap::from([(id.clone(), Arc::new(table))]),
            config,
            self.files.clone(),
            Some(self),
        );
        runtime.logs = self.logs.clone();
        runtime.tokenizers = self.tokenizers.clone();
        runtime.global = self.global.clone();
        runtime.organizations = self.organizations.clone();
        Ok(runtime)
    }

    /// The caller pays for the request and sees it in the usage, like any other.
    pub(crate) async fn test(
        &self,
        caller: Caller,
        provider: &config::Provider,
        credential: &str,
        model: &str,
    ) -> ModelTest {
        let started = Instant::now();
        let answer = match self.pinned(provider, credential, model) {
            Ok(runtime) => runtime.ask(caller, &provider.id, model).await,
            Err(error) => Err(error),
        };
        let latency_ms = started.elapsed().as_millis() as u64;
        let (status, reply, error) = match answer {
            Ok((status, text)) if status.is_success() => (Some(status), Some(text), None),
            Ok((status, text)) => (Some(status), None, Some(text)),
            Err(Error::Upstream(Failure::Rejected(status))) => {
                (Some(status), None, Some(status.to_string()))
            }
            Err(Error::Upstream(Failure::Refused(_, response))) => (
                Some(response.status),
                None,
                Some(refusal(response.status, &response.body)),
            ),
            Err(error) => (None, None, Some(explain(&error))),
        };
        ModelTest {
            ok: error.is_none(),
            status: status.map(|status| status.as_u16()),
            latency_ms,
            reply,
            error,
        }
    }

    async fn ask(
        self,
        caller: Caller,
        provider: &str,
        model: &str,
    ) -> Result<(StatusCode, String), Error> {
        let paths = self.routes.get(provider).ok_or(Error::NoTarget)?;
        let path = |operation| paths.paths(Some(model)).get(operation, false, false);
        let operation = OPERATIONS
            .into_iter()
            .find(|&operation| path(operation).is_some_and(|path| path.preserves_protocol()))
            .or_else(|| {
                OPERATIONS
                    .into_iter()
                    .find(|&operation| path(operation).is_some())
            })
            .ok_or(Error::NoTarget)?;
        let mut headers = HeaderMap::new();
        headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
        if operation.dialect() == Dialect::Claude {
            headers.insert("anthropic-version", HeaderValue::from_static("2023-06-01"));
        }
        let (path, body) = message(operation.dialect(), model);
        let call = Call {
            route: Route {
                operation,
                model: Some(model.into()),
                session: None,
                resources: Vec::new(),
            },
            request: Request {
                method: Method::POST,
                path,
                query: None,
                headers,
                body: Body::Complete(body.to_string().into()),
            },
        };
        let deadline = tokio::time::Instant::now() + self.config.deadline;
        let session = Arc::new(self).session(super::Entrance::Verified(caller));
        let mut response = session.execute(call).await?.response;
        tokio::time::timeout_at(deadline, exchange::collect(&mut response, MAX_REPLY))
            .await
            .map_err(|_| Error::Limit)??;
        let Body::Complete(body) = &response.body else {
            return Err(Error::Unavailable);
        };
        let status = response.status;
        if !status.is_success() {
            return Ok((status, refusal(status, body)));
        }
        let value: Value = serde_json::from_slice(body)
            .map_err(|_| Error::Upstream(Failure::InvalidResponse("not JSON".into())))?;
        Ok((status, shorten(&reply(operation.dialect(), &value))))
    }
}

fn message(dialect: Dialect, model: &str) -> (String, Value) {
    let messages = json!([{"role": "user", "content": "ping"}]);
    match dialect {
        Dialect::Gemini => (
            format!("/v1beta/models/{model}:generateContent"),
            json!({
                "contents": [{"role": "user", "parts": [{"text": "ping"}]}],
                "generationConfig": {"maxOutputTokens": 16},
            }),
        ),
        Dialect::Claude => (
            "/v1/messages".into(),
            json!({"model": model, "messages": messages, "max_tokens": 16}),
        ),
        Dialect::OpenAiChat => (
            "/v1/chat/completions".into(),
            json!({"model": model, "messages": messages, "max_tokens": 16}),
        ),
        _ => (
            "/v1/responses".into(),
            json!({"model": model, "input": "ping", "max_output_tokens": 16}),
        ),
    }
}

fn texts<'a>(items: &'a Value, own: &'a str) -> impl Iterator<Item = &'a str> {
    let items = items.as_array().into_iter().flatten();
    items.filter_map(move |item| item[own].as_str())
}

fn reply(dialect: Dialect, value: &Value) -> String {
    match dialect {
        Dialect::Gemini => texts(&value["candidates"][0]["content"]["parts"], "text").collect(),
        Dialect::Claude => texts(&value["content"], "text").collect(),
        Dialect::OpenAiChat => value["choices"][0]["message"]["content"]
            .as_str()
            .unwrap_or_default()
            .into(),
        _ => {
            let output = value["output"].as_array().into_iter().flatten();
            let messages = output.filter(|item| item["type"] == "message");
            messages
                .flat_map(|item| texts(&item["content"], "text"))
                .collect()
        }
    }
}

fn refusal(status: StatusCode, body: &[u8]) -> String {
    let value: Value = serde_json::from_slice(body).unwrap_or_default();
    let reason = ["/error/message", "/message", "/detail", "/error"]
        .into_iter()
        .find_map(|place| value.pointer(place)?.as_str());
    reason.map_or_else(|| status.to_string(), shorten)
}

fn explain(error: &Error) -> String {
    let detail = match error {
        Error::InvalidRequest { field, reason } => format!("{field}: {reason}"),
        Error::Upstream(
            Failure::Unavailable(reason)
            | Failure::Transport(reason)
            | Failure::InvalidResponse(reason),
        ) => reason.clone(),
        Error::Conversion(reason) | Error::Reply(reason) => reason.to_string(),
        _ => return error.to_string(),
    };
    shorten(&format!("{error}: {detail}"))
}

fn shorten(text: &str) -> String {
    text.chars().take(MAX_TEXT).collect()
}
