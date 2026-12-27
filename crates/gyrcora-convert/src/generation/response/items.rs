//! IR values shared by the dialects: building, positions, credentials and tool input.
use super::{Report, Result, error};
use crate::generation::hosted::Pending;
use gyrcora_ir::{
    Origin,
    generation::{
        Candidate, CitationSource, Content, Execution, Finish, Item, ItemBody, Json, Message, Part,
        Role, Sealed, Span, Thought, ToolCall, ToolInput, ToolName, ToolOutput, ToolResult, Unit,
    },
};
use gyrcora_protocol::Dialect;
use serde_json::{Value, json};

pub(crate) fn part(body: Content) -> Part {
    Part {
        body,
        signature: None,
        cache_control: None,
        citations: Vec::new(),
    }
}

pub(crate) fn text(text: impl Into<String>) -> Part {
    part(Content::Text(text.into()))
}

pub(crate) fn item(body: ItemBody) -> Item {
    Item {
        id: None,
        status: None,
        body,
    }
}

pub(crate) fn message(content: Vec<Part>) -> Message {
    Message {
        role: Role::Assistant,
        name: None,
        phase: None,
        content,
    }
}

pub(crate) fn thought() -> Thought {
    Thought {
        text: Vec::new(),
        summary: Vec::new(),
        encrypted: None,
        redacted: None,
    }
}

pub(crate) fn name(name: impl Into<String>) -> ToolName {
    ToolName {
        namespace: None,
        name: name.into(),
    }
}

pub(crate) fn call(call_id: Option<String>, tool: ToolName, input: ToolInput) -> ToolCall {
    ToolCall {
        call_id: Some(call_id.unwrap_or_else(call_id_of_gateway)),
        tool,
        execution: Execution::Client,
        input,
        signature: None,
    }
}

/// Tools that the upstream already ran. A client must not run them again.
pub(crate) fn hosted(call_id: Option<String>, tool: ToolName, input: ToolInput) -> ToolCall {
    ToolCall {
        execution: Execution::Server,
        ..call(call_id, tool, input)
    }
}

pub(crate) fn result(call_id: Option<String>, tool: ToolName, output: ToolOutput) -> ToolResult {
    ToolResult {
        call_id,
        tool: Some(tool),
        is_error: None,
        output,
        signature: None,
    }
}

pub(crate) fn candidate(index: usize, items: Vec<Item>, finish: Finish) -> Candidate {
    Candidate {
        index,
        items,
        finish: Some(finish),
        continuation_token: None,
        logprobs: Vec::new(),
        grounding: Vec::new(),
        safety: Vec::new(),
    }
}

/// Neighboring content shares a message. Everything else is an item of its own.
#[derive(Default)]
pub(crate) struct Items {
    items: Vec<Item>,
    parts: Vec<Part>,
    code: Pending,
}

impl Items {
    pub fn part(&mut self, part: Part) {
        self.parts.push(part);
    }

    /// Code that the provider ran, or its result. The two are paired as in a stream.
    pub fn code(&mut self, id: Option<String>, part: Part) {
        let piece = item(ItemBody::Message(message(vec![part])));
        if let Some(Item {
            body: ItemBody::Message(run),
            ..
        }) = self.code.piece(id, piece)
        {
            self.parts.extend(run.content);
        }
    }

    pub fn item(&mut self, item: Item) {
        self.close();
        self.items.push(item);
    }

    pub fn body(&mut self, body: ItemBody) {
        self.item(item(body));
    }

    fn close(&mut self) {
        if !self.parts.is_empty() {
            let message = message(std::mem::take(&mut self.parts));
            self.items.push(item(ItemBody::Message(message)));
        }
    }

    /// Code without a result comes last, as in a stream.
    pub fn finish(mut self) -> Vec<Item> {
        for item in self.code.rest() {
            if let ItemBody::Message(run) = item.body {
                self.parts.extend(run.content);
            }
        }
        self.close();
        self.items
    }
}

/// Marks IDs of calls whose upstream sent none. They are not part of the native call.
pub(crate) const GATEWAY_CALL: &str = "call_gw_";

fn call_id_of_gateway() -> String {
    super::id(GATEWAY_CALL)
}

pub(crate) fn for_client(call: &ToolCall) -> bool {
    !matches!(call.execution, Execution::Server)
}

pub(crate) fn calls_client(item: &Item) -> bool {
    match &item.body {
        ItemBody::ToolCall(call) => for_client(call),
        ItemBody::Message(message) => message
            .content
            .iter()
            .any(|part| matches!(&part.body, Content::ToolCall(call) if for_client(call))),
        _ => false,
    }
}

/// Calls, results and reasoning within a message become items of their own.
pub(crate) fn flatten(items: Vec<Item>) -> Vec<Item> {
    let mut out = Vec::with_capacity(items.len());
    for source in items {
        let Item {
            mut id,
            status,
            body,
        } = source;
        let ItemBody::Message(source) = body else {
            out.push(Item { id, status, body });
            continue;
        };
        let mut parts = Vec::with_capacity(source.content.len());
        let mut push = |body, id: &mut Option<String>| {
            out.push(Item {
                id: id.take(),
                status: status.clone(),
                body,
            });
        };
        let wrap = |parts: &mut Vec<Part>| {
            let mut message = message(std::mem::take(parts));
            message.phase = source.phase.clone();
            ItemBody::Message(message)
        };
        for part in source.content {
            let body = match part.body {
                Content::Reasoning(mut thought) => {
                    thought.encrypted = thought.encrypted.or(part.signature);
                    ItemBody::Reasoning(thought)
                }
                Content::ToolCall(mut call) => {
                    call.signature = call.signature.or(part.signature);
                    ItemBody::ToolCall(call)
                }
                Content::ToolResult(mut result) => {
                    result.signature = result.signature.or(part.signature);
                    ItemBody::ToolResult(result)
                }
                _ => {
                    parts.push(part);
                    continue;
                }
            };
            if !parts.is_empty() {
                push(wrap(&mut parts), &mut id);
            }
            push(body, &mut id);
        }
        if !parts.is_empty() {
            push(wrap(&mut parts), &mut id);
        }
    }
    out
}

/// The result of a hosted call, wherever it follows.
pub(crate) fn take_result(
    items: &mut [Option<Item>],
    call_id: Option<&String>,
) -> Option<ToolResult> {
    let found = items.iter_mut().find(|item| {
        matches!(item, Some(Item { body: ItemBody::ToolResult(result), .. })
            if result.call_id.is_some() && result.call_id.as_ref() == call_id)
    })?;
    match found.take()?.body {
        ItemBody::ToolResult(result) => Some(result),
        _ => None,
    }
}

/// Sources reported next to the answer go with its last text, still without a position.
pub(crate) fn ground(candidate: &mut Candidate) {
    if candidate.grounding.is_empty() {
        return;
    }
    let last = candidate.items.iter_mut().rev().find_map(|item| {
        let ItemBody::Message(message) = &mut item.body else {
            return None;
        };
        let mut parts = message.content.iter_mut().rev();
        parts.find(|part| matches!(&part.body, Content::Text(text) if !text.is_empty()))
    });
    if let Some(part) = last {
        part.citations.append(&mut candidate.grounding);
    }
}

pub(crate) fn characters(text: &str) -> u64 {
    text.chars().count() as u64
}

/// Everything in this text is supported by the same sources.
pub(crate) fn whole(text: &str) -> Option<Span> {
    (!text.is_empty()).then(|| Span {
        start: 0,
        end: characters(text),
        unit: Unit::Character,
    })
}

pub(crate) fn character_range(span: &Span, text: &str) -> Option<(u64, u64)> {
    let characters = |end: u64| Some(characters(text.get(..usize::try_from(end).ok()?)?));
    match span.unit {
        Unit::Character => Some((span.start, span.end)),
        Unit::Utf8Byte => characters(span.start).zip(characters(span.end)),
        Unit::Page | Unit::Block | Unit::Millisecond => None,
    }
}

pub(crate) fn byte_range(span: &Span, text: &str) -> Option<(usize, usize)> {
    let offset = |character: u64| {
        let mut ends = text.char_indices().map(|(at, _)| at).chain([text.len()]);
        ends.nth(usize::try_from(character).ok()?)
    };
    match span.unit {
        Unit::Character => offset(span.start).zip(offset(span.end)),
        Unit::Utf8Byte => usize::try_from(span.start)
            .ok()
            .zip(usize::try_from(span.end).ok()),
        Unit::Page | Unit::Block | Unit::Millisecond => None,
    }
}

pub(crate) fn is_link(address: &str) -> bool {
    address.starts_with("https://") || address.starts_with("http://")
}

/// The link of a citation, for clients that only know web sources.
pub(crate) fn link(source: &CitationSource) -> Option<(&str, &str)> {
    match source {
        CitationSource::Url { url, title } => Some((url, title.as_deref().unwrap_or_default())),
        CitationSource::SearchResult { source, title, .. } if is_link(source) => {
            Some((source, title.as_deref().unwrap_or_default()))
        }
        CitationSource::File { id, filename, .. } if is_link(id) => {
            Some((id, filename.as_deref().unwrap_or_default()))
        }
        _ => None,
    }
}

pub(crate) fn seal(dialect: Dialect, value: String) -> Option<Sealed> {
    (!value.is_empty()).then(|| Sealed {
        source: Origin {
            format: dialect.as_str().into(),
            issuer: None,
        },
        model: None,
        value: value.into(),
    })
}

/// A credential is only usable by the format that issued it.
pub(crate) fn unseal(sealed: &Option<Sealed>, dialect: Dialect) -> Option<String> {
    let sealed = sealed
        .as_ref()
        .filter(|sealed| sealed.source.format == dialect.as_str())?;
    String::from_utf8(sealed.value.to_vec()).ok()
}

/// The readable text for clients with one reasoning field. Encrypted content has none.
/// Raw text comes first, as it does in a stream.
pub(crate) fn visible(thought: &Thought, report: &mut Report) -> String {
    let raw = thought.text.concat();
    if raw.is_empty() {
        return thought.summary.join("\n\n");
    }
    if thought.summary.iter().any(|summary| !summary.is_empty()) {
        report.loss(
            "reasoning",
            "the client has one reasoning field, the other form is dropped",
        );
    }
    raw
}

pub(crate) fn json_bytes(value: &Value) -> Json {
    Json(value.to_string().into())
}

/// Namespaces only exist in Responses.
pub(crate) fn flat_name(tool: ToolName) -> String {
    match tool.namespace {
        Some(namespace) => format!("{namespace}__{}", tool.name),
        None => tool.name,
    }
}

/// Tool input as JSON text. Invalid arguments stay exactly as the model wrote them.
pub(crate) fn arguments_text(input: ToolInput) -> Result<String> {
    let bytes = match input {
        ToolInput::Arguments(bytes) | ToolInput::Object(Json(bytes)) => bytes,
        other => return Ok(structured(other).to_string()),
    };
    if bytes.is_empty() {
        return Ok("{}".into());
    }
    String::from_utf8(bytes.into()).map_err(|_| error("arguments", "tool input is not UTF-8"))
}

/// Tool input as an object. Repairing what the model wrote would be a guess.
pub(crate) fn arguments_object(input: ToolInput) -> Result<Value> {
    let bytes = match input {
        ToolInput::Arguments(bytes) | ToolInput::Object(Json(bytes)) => bytes,
        other => return Ok(structured(other)),
    };
    if bytes.iter().all(u8::is_ascii_whitespace) {
        return Ok(json!({}));
    }
    match serde_json::from_slice(&bytes) {
        Ok(value @ Value::Object(_)) => Ok(value),
        _ => Err(error(
            "arguments",
            "the model wrote tool arguments that are not a JSON object",
        )),
    }
}

/// Inputs that are not plain arguments, as the arguments of the wrapping function.
fn structured(input: ToolInput) -> Value {
    match input {
        ToolInput::Text(input) => json!({"input": input}),
        ToolInput::Code { language, source } => match language {
            Some(language) => json!({"language": language, "code": source}),
            None => json!({"code": source}),
        },
        ToolInput::Search { queries } => json!({"queries": queries}),
        ToolInput::Approval {
            request_id,
            approved,
            reason,
        } => json!({"request_id": request_id, "approved": approved, "reason": reason}),
        ToolInput::Arguments(bytes)
        | ToolInput::Object(Json(bytes))
        | ToolInput::Builtin {
            input: Json(bytes), ..
        } => serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    }
}

/// The readable output of a hosted tool.
pub(crate) fn output_text(output: ToolOutput) -> String {
    match output {
        ToolOutput::Text(text) => text,
        ToolOutput::Json(json) => String::from_utf8_lossy(&json.0).into_owned(),
        ToolOutput::Parts(parts) => {
            let texts = parts.into_iter().filter_map(|part| match part.body {
                Content::Text(text) => Some(text),
                _ => None,
            });
            texts.collect::<Vec<_>>().join("\n")
        }
        ToolOutput::Error { message, .. } => message,
        ToolOutput::Found(_) | ToolOutput::ApprovalRequired { .. } => String::new(),
    }
}

/// Every answer ends with a reason. Without one the response was cut off.
pub(crate) fn finish_of(candidate: &mut Candidate) -> Result<Finish> {
    candidate
        .finish
        .take()
        .ok_or_else(|| error("finish", "the response ended without a finish reason"))
}

/// Endings the client could only mistake for a normal one.
pub(crate) fn abnormal(finish: &Finish) -> crate::ConversionError {
    let reason = match finish {
        Finish::PauseTurn => "the upstream paused its turn, which the client cannot continue",
        Finish::Compacted => "the upstream stopped after compaction, which the client cannot show",
        Finish::SchemaFailed => "the output does not match the requested schema",
        Finish::InvalidToolCall => "the model produced an invalid tool call",
        Finish::Other(raw) => {
            return error("finish", format!("the upstream stopped with {raw}"));
        }
        _ => "the client cannot show how the response ended",
    };
    error("finish", reason)
}

/// Seconds since the epoch, now when the upstream did not say.
pub(crate) fn created(at: Option<std::time::SystemTime>) -> u64 {
    match at.and_then(|at| at.duration_since(std::time::UNIX_EPOCH).ok()) {
        Some(elapsed) => elapsed.as_secs(),
        None => web_time::SystemTime::now()
            .duration_since(web_time::UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_secs()),
    }
}

pub(crate) fn created_at(seconds: Option<Value>) -> Option<std::time::SystemTime> {
    let seconds = seconds?.as_u64().filter(|seconds| *seconds > 0)?;
    std::time::UNIX_EPOCH.checked_add(std::time::Duration::from_secs(seconds))
}

/// The tiers both OpenAI protocols declare. The IR uses their names.
pub(crate) fn openai_tier(tier: Option<String>, report: &mut Report) -> Option<String> {
    let known = [
        "auto",
        "default",
        "flex",
        "scale",
        "priority",
        "fast",
        "ultrafast",
    ];
    let tier = tier?;
    if !known.contains(&tier.as_str()) {
        report.loss("service_tier", "the client has no such tier");
        return None;
    }
    Some(tier)
}

/// Claude and Gemini call the default tier `standard`.
pub(crate) fn decode_tier(tier: Option<String>) -> Option<String> {
    tier.filter(|tier| tier != "unspecified")
        .map(|tier| match tier.as_str() {
            "standard" => "default".into(),
            _ => tier,
        })
}

pub(crate) fn encode_tier(
    tier: Option<String>,
    known: &[&str],
    report: &mut Report,
) -> Option<String> {
    let tier = match tier?.as_str() {
        "default" => "standard".to_owned(),
        tier => tier.to_owned(),
    };
    if !known.contains(&tier.as_str()) {
        report.loss("service_tier", "the client has no such tier");
        return None;
    }
    Some(tier)
}
