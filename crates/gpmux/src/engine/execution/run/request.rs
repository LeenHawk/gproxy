//! Validate request framing and inspect routing metadata before scheduling.
use super::super::{exchange, managed};
use crate::{
    Error, Resource,
    protocol::{Operation, OperationKind},
    transport::{Body, Request},
};
use std::time::Instant;

pub(super) async fn inspect(
    operation: Operation,
    request: &mut Request,
    limit: usize,
    deadline: Instant,
) -> Result<(), Error> {
    // Model selection and ownership checks must see the same JSON that
    // will be forwarded. Only the two image/video endpoints also accept forms.
    let kind = operation.kind();
    let form = matches!(kind, OperationKind::EditImage | OperationKind::CreateVideo)
        && !request.headers.contains_key(http::header::CONTENT_ENCODING)
        && request
            .headers
            .get(http::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| {
                v.split(';')
                    .next()
                    .unwrap_or_default()
                    .trim()
                    .eq_ignore_ascii_case("multipart/form-data")
            });
    if !form
        && (managed::accepts(operation) || kind == OperationKind::CreateSpeech)
        && kind != OperationKind::CreateConversationItems
    {
        tokio::time::timeout_at(
            deadline.into(),
            exchange::json_object(request, limit, kind == OperationKind::CreateConversation),
        )
        .await
        .map_err(|_| Error::Limit)??;
    }
    Ok(())
}

/// Request fields needed before a target is known.
#[derive(Default)]
pub(super) struct Metadata {
    pub(super) background: bool,
    pub(super) streaming: bool,
    pub(super) store: Option<bool>,
    pub(super) previous_response_id: Option<String>,
    pub(super) resource: Option<Resource>,
}

impl Metadata {
    pub(super) fn read(
        request: &Request,
        product: Option<&str>,
        kind: OperationKind,
    ) -> Result<Self, Error> {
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
            && crate::engine::upstream::format(&request.headers)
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
                    .map_err(|_| crate::api::invalid("body", "invalid speech metadata"))?;
                if speech.model.is_some() && speech.model.as_deref() != product {
                    return Err(crate::api::invalid(
                        "model",
                        "request model differs from the routed model",
                    ));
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
                    .map_err(|_| crate::api::invalid("body", "invalid interaction metadata"))?;
                let model = match (&f.model, &f.agent) {
                    (Some(name), None) | (None, Some(name)) => Some(name.as_str()),
                    (None, None) if f.previous_interaction_id.is_some() => None,
                    _ => return Err(crate::api::invalid("model", "expected one model or agent")),
                };
                if model.is_some() && model != product {
                    return Err(crate::api::invalid(
                        "model",
                        "request model differs from the routed model",
                    ));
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
                .map_err(|_| crate::api::invalid("body", "invalid request metadata"))?;
            if fields.model.is_some() && fields.model.as_deref() != product {
                return Err(crate::api::invalid(
                    "model",
                    "request model differs from the routed model",
                ));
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
