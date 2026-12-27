//! Operations that a model performs are one generation with a fixed task.
use super::{Result, bare, native_model, versioned};
use crate::{
    CHAT, CLAUDE, RESPONSES,
    family::{error, id, json_request, parse, segment},
    generation::{
        Options,
        request::{encode, mcp},
        stream::translate,
    },
    state::Turn,
};
use bytes::Bytes;
use gyrcora_ir::generation::{
    Content, Field, Input, Item, ItemBody, Message, Part, Reasoning, Role, ThinkingMode,
};
use gyrcora_protocol::{
    Dialect, Operation,
    openai::{memory as m, responses as r},
    transport::{Request, Response},
};
use http::HeaderValue;

pub(super) fn request(target: Operation, mut input: Input, turn: &Turn) -> Result<Request> {
    let mut report = turn.applied.clone();
    let model = native_model(turn, input.model.take())?;
    input.model = Some(model.clone());
    input.stream = Field::Value(false);
    let unlimited = !matches!(input.sampling.max_output_tokens, Field::Value(_));
    if target == CLAUDE && unlimited {
        input.sampling.max_output_tokens = Field::Value(32_768);
        report.defaulted("max_tokens", "Claude requires an output limit, using 32768");
    }
    let body = encode(target.dialect(), input, &mut report)?;
    let path = if target == RESPONSES {
        "/v1/responses".into()
    } else if target == CHAT {
        "/v1/chat/completions".into()
    } else if target == CLAUDE {
        "/v1/messages".into()
    } else {
        format!("/v1beta/models/{}:generateContent", segment(bare(&model)))
    };
    let mut request = versioned(json_request(path, &body)?, target);
    if target == CLAUDE && mcp::is_used(&body) {
        let beta = HeaderValue::from_static(mcp::BETA);
        request.headers.insert("anthropic-beta", beta);
    }
    Ok(request)
}

pub(super) fn message(role: Role, content: Vec<Part>) -> Item {
    Item {
        id: None,
        status: None,
        body: ItemBody::Message(Message {
            role,
            name: None,
            phase: None,
            content,
        }),
    }
}

pub(super) fn text(text: impl Into<String>) -> Part {
    Part {
        body: Content::Text(text.into()),
        signature: None,
        cache_control: None,
        citations: Vec::new(),
    }
}

/// A request with one instruction and the data it applies to.
pub(super) fn task(model: String, instruction: &str, data: String) -> Input {
    let system = Message {
        role: Role::System,
        name: None,
        phase: None,
        content: vec![text(instruction)],
    };
    Input {
        model: Some(model),
        instructions: Field::Value(vec![system]),
        items: Field::Value(vec![message(Role::User, vec![text(data)])]),
        ..Input::default()
    }
}

/// Codex controls. `model_defined` leaves the effort to the upstream.
pub(super) fn reasoning(native: Option<m::Reasoning>, turn: &Turn) -> Field<Reasoning> {
    let Some(native) = native else {
        return Field::Absent;
    };
    if native.context.is_some() {
        turn.applied
            .loss("reasoning.context", "OpenAI-only reasoning control");
    }
    let mut out = Reasoning::default();
    match native.effort.as_deref() {
        None | Some(MODEL_DEFINED) => {}
        Some("none") => out.mode = Field::Value(ThinkingMode::Disabled),
        Some(effort) => out.effort = Field::Value(effort.to_owned()),
    }
    let summary = native.summary.and_then(|summary| match summary {
        m::ReasoningSummary::Auto => Some("auto"),
        m::ReasoningSummary::Concise => Some("concise"),
        m::ReasoningSummary::Detailed => Some("detailed"),
        m::ReasoningSummary::None => None,
    });
    if let Some(summary) = summary {
        out.summary = Field::Value(summary.to_owned());
    }
    Field::Value(out)
}

pub(super) const MODEL_DEFINED: &str = "model_defined";

pub(super) struct Answer {
    pub text: String,
    /// The answer ended at a limit.
    pub cut: bool,
    pub links: Vec<Link>,
    pub usage: Option<r::ResponseUsage>,
    pub envelope: Response<()>,
}

pub(super) struct Link {
    pub url: String,
    pub title: String,
}

/// Read the reply in the Responses form, which covers what every target reports.
pub(super) async fn answer(target: Operation, response: Response, turn: &Turn) -> Result<Answer> {
    let options = Options {
        model: String::new(),
        stream: false,
        include_usage: false,
        encrypted: false,
        response_id: id("resp_"),
        event_limit: turn.event_limit,
        document_limit: turn.limit,
        report: turn.applied.clone(),
        replay: Default::default(),
        tools: Default::default(),
        searchable: Default::default(),
        array: false,
        structured: false,
        wires: Default::default(),
        settings: Default::default(),
    };
    let response = translate(
        target.dialect(),
        Dialect::OpenAiResponses,
        response,
        options,
    )
    .await?;
    let body: r::GenerateContentResponseBody = parse(&response.body)?;
    if let Some(failure) = body.error {
        return Err(error("response.error", failure.message));
    }
    let cut = match body.status {
        Some(r::ResponseStatus::Completed) | None => false,
        Some(r::ResponseStatus::Incomplete) => true,
        _ => return Err(error("response.status", "the response has not finished")),
    };
    let mut texts = Vec::new();
    let mut links: Vec<Link> = Vec::new();
    for item in body.output {
        let message = match item {
            r::ResponseOutputItem::Message(message) => message,
            r::ResponseOutputItem::FunctionCall(_) | r::ResponseOutputItem::CustomToolCall(_) => {
                return Err(error("response.output", "the model called a tool instead"));
            }
            _ => continue,
        };
        for part in message.content {
            let part = match part {
                r::OutputContent::Text(part) => part,
                r::OutputContent::Refusal(_) => {
                    return Err(error("response.output", "the model refused the task"));
                }
            };
            for annotation in part.annotations {
                if let r::OutputAnnotation::Url(link) = annotation
                    && web(&link.url)
                    && links.iter().all(|known| known.url != link.url)
                {
                    links.push(Link {
                        url: link.url,
                        title: link.title,
                    });
                }
            }
            texts.push(part.text);
        }
    }
    let text = texts.join("\n");
    if text.trim().is_empty() {
        return Err(error("response.output", "the model returned no text"));
    }
    Ok(Answer {
        text,
        cut,
        links,
        usage: body.usage.flatten(),
        envelope: Response {
            status: response.status,
            headers: response.headers,
            body: (),
        },
    })
}

impl Answer {
    /// Half a summary would replace the original without a trace.
    pub fn whole(self) -> Result<Self> {
        if self.cut {
            return Err(error("response.status", "the summary was cut off"));
        }
        Ok(self)
    }
}

pub(super) fn reopen(envelope: Response<()>) -> Response {
    Response {
        status: envelope.status,
        headers: envelope.headers,
        body: gyrcora_protocol::transport::Body::Complete(Bytes::new()),
    }
}

/// A public link without credentials.
pub(super) fn web(url: &str) -> bool {
    url::Url::parse(url).is_ok_and(|url| {
        matches!(url.scheme(), "http" | "https")
            && url.has_host()
            && url.username().is_empty()
            && url.password().is_none()
    })
}
