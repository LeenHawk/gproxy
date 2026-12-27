use crate::generation::{
    Report, error,
    request::{
        Result,
        controls::{
            self, CACHE_EXPLICIT, CACHE_OFF, Thinking, breakpoint, ignore, is_set, lose,
            openai_ttl, output_limit, reject_continuation, service_tier,
        },
        fields::{put, value},
        history::{Entry, History, arguments_text, output_parts, take_mark},
        media::{self, Form, Kind},
        tools::{self, Choice, Declared},
    },
};
use gyrcora_ir::generation::{
    CacheControl, Content, Context, Field, Format, Input, Modality, OutputConfig, Part, Role,
    Sampling, Sealed, StreamOptions, Thought, Tool, ToolInput, ToolKind,
};
use gyrcora_protocol::Dialect;
use serde_json::{Map, Value, json};

const CHAT: Dialect = Dialect::OpenAiChat;

pub(in crate::generation::request) fn encode(input: Input, report: &mut Report) -> Result<Value> {
    let Input {
        model,
        instructions,
        items,
        multi_agent,
        continuation,
        context,
        sampling,
        reasoning,
        output,
        tools,
        tool_choice,
        parallel_tool_calls,
        max_tool_calls,
        safety,
        stream,
        stream_options,
        background,
        store,
        service_tier: tier,
        user,
        safety_identifier,
        metadata,
    } = input;
    reject_continuation(continuation)?;
    if matches!(&multi_agent, Field::Value(agents) if agents.enabled) {
        return Err(error("multi_agent", "target has no hosted sub-agents"));
    }
    if controls::is_true(&background) {
        return Err(error("background", "target has no background requests"));
    }
    lose(
        is_set(&max_tool_calls),
        "max_tool_calls",
        "target has no tool call limit",
        report,
    );
    lose(
        !safety.is_empty(),
        "safety",
        "target has no safety thresholds",
        report,
    );

    let limit = output_limit(&sampling, report);
    let mut history = History::new(CHAT, instructions, items, report)?;
    let mut thinking = Thinking::new(history.reasoning.take().map_or(reasoning, Field::Value));
    let mut body = Map::new();
    put(&mut body, "model", model);

    let mut messages = Vec::new();
    if !history.system.is_empty() {
        let parts = std::mem::take(&mut history.system);
        messages.push(json!({ "role": "system", "content": system_content(parts)? }));
    }
    let entries = std::mem::take(&mut history.entries);
    encode_messages(entries, &mut messages, report)?;
    body.insert("messages".into(), messages.into());

    encode_context(context, &mut body, report);
    encode_sampling(sampling, limit, &mut body, report);

    let effort = thinking.openai_effort(limit, report).filter(|effort| {
        let known = matches!(
            effort.as_str(),
            "none" | "minimal" | "low" | "medium" | "high" | "xhigh" | "max"
        );
        lose(
            !known,
            "reasoning.effort",
            "target has no custom effort",
            report,
        );
        known
    });
    put(&mut body, "reasoning_effort", effort);
    lose(
        thinking.show.is_some(),
        "reasoning.include_thoughts",
        "target has no control over visible reasoning",
        report,
    );
    lose(
        thinking.encrypted,
        "reasoning.include_encrypted_content",
        "target does not return reasoning credentials",
        report,
    );

    encode_output(output, &mut body, report)?;

    let mut search = None;
    let mut declared = Vec::new();
    let mut list = Vec::new();
    for tool in value(tools).unwrap_or_default() {
        if let ToolKind::WebSearch { .. } = &tool.kind {
            search = Some(encode_search(tool, report)?);
            continue;
        }
        let name = tool.name.clone();
        if let Some(value) = encode_tool(&name, tool, report)? {
            let kind = value["type"].as_str().unwrap_or_default().to_owned();
            list.push(value);
            declared.push(Declared { name, kind });
        }
    }
    let choice = tools::choice(tool_choice, CHAT, &declared, report).map(encode_choice);
    if !list.is_empty() {
        body.insert("tools".into(), list.into());
        put(&mut body, "parallel_tool_calls", value(parallel_tool_calls));
    }
    put(&mut body, "tool_choice", choice);
    put(&mut body, "web_search_options", search);

    put(&mut body, "stream", value(stream));
    if let Field::Value(StreamOptions {
        include_usage,
        include_obfuscation,
    }) = stream_options
    {
        let mut options = Map::new();
        put(&mut options, "include_usage", value(include_usage));
        put(
            &mut options,
            "include_obfuscation",
            value(include_obfuscation),
        );
        if !options.is_empty() {
            body.insert("stream_options".into(), options.into());
        }
    }
    put(&mut body, "store", value(store));
    put(&mut body, "service_tier", service_tier(tier, CHAT, report));
    put(&mut body, "user", value(user));
    put(&mut body, "safety_identifier", value(safety_identifier));
    put(
        &mut body,
        "metadata",
        value(metadata).map(controls::metadata),
    );
    Ok(Value::Object(body))
}

fn encode_context(context: Context, body: &mut Map<String, Value>, report: &mut Report) {
    let Context {
        cached_content,
        cache_key,
        cache_retention,
        cache_control,
        truncation,
        edits,
        prompt,
        container,
    } = context;
    for (present, field) in [
        (is_set(&cached_content), "context.cached_content"),
        (is_set(&truncation), "context.truncation"),
        (is_set(&edits), "context.edits"),
        (is_set(&prompt), "context.prompt"),
        (is_set(&container), "context.container"),
    ] {
        lose(
            present,
            field,
            "target has no matching context control",
            report,
        );
    }
    put(body, "prompt_cache_key", value(cache_key));
    put(body, "prompt_cache_retention", value(cache_retention));
    if let Some(cache) = value(cache_control) {
        put(
            body,
            "prompt_cache_options",
            Some(cache_options(&cache, false)),
        );
    }
}

/// Chat declares only the short lifetime for request-level caching.
pub(in crate::generation::request) fn cache_options(cache: &CacheControl, long: bool) -> Value {
    let explicit = matches!(cache.kind.as_str(), CACHE_OFF | CACHE_EXPLICIT);
    let mut out = json!({ "mode": if explicit { "explicit" } else { "implicit" } });
    if let Some(ttl) = openai_ttl(cache) {
        out["ttl"] = if long { ttl.into() } else { "30m".into() };
    }
    out
}

fn encode_sampling(
    sampling: Sampling,
    limit: Option<u64>,
    body: &mut Map<String, Value>,
    report: &mut Report,
) {
    let Sampling {
        candidates,
        max_output_tokens: _,
        max_completion_tokens: _,
        temperature,
        top_p,
        top_k,
        seed,
        stop,
        frequency_penalty,
        presence_penalty,
        logit_bias,
        logprobs,
        top_logprobs,
    } = sampling;
    put(body, "n", value(candidates));
    put(body, "max_completion_tokens", limit);
    put(body, "temperature", value(temperature));
    put(body, "top_p", value(top_p));
    put(body, "seed", value(seed));
    put(body, "stop", value(stop).filter(|stop| !stop.is_empty()));
    put(body, "frequency_penalty", value(frequency_penalty));
    put(body, "presence_penalty", value(presence_penalty));
    if let Some(bias) = value(logit_bias) {
        body.insert("logit_bias".into(), json!(bias));
    }
    put(body, "logprobs", value(logprobs));
    put(body, "top_logprobs", value(top_logprobs));
    lose(
        is_set(&top_k),
        "sampling.top_k",
        "target has no top-k sampling",
        report,
    );
}

fn encode_output(
    output: OutputConfig,
    body: &mut Map<String, Value>,
    report: &mut Report,
) -> Result<()> {
    let OutputConfig {
        modalities,
        format,
        mime_type,
        verbosity,
        audio,
        image,
        prediction,
        include,
    } = output;
    // Audio output needs a voice and a format, which only Chat names this way.
    let audio = value(audio).and_then(|audio| Some((audio.voice?, audio.format?)));
    match (audio, modalities) {
        (Some((voice, format)), Field::Value(list))
            if list.iter().any(|item| matches!(item, Modality::Audio)) =>
        {
            let text = list.iter().any(|item| matches!(item, Modality::Text));
            let names: &[&str] = if text { &["text", "audio"] } else { &["audio"] };
            body.insert("modalities".into(), json!(names));
            body.insert("audio".into(), json!({ "voice": voice, "format": format }));
        }
        (_, modalities) => controls::text_output(modalities, report)?,
    }
    match value(format) {
        None | Some(Format::Text) => {}
        Some(Format::JsonObject) => {
            body.insert("response_format".into(), json!({ "type": "json_object" }));
        }
        Some(Format::JsonSchema {
            name,
            description,
            schema,
            strict,
        }) => {
            let schema = tools::openai_schema(name, description, &schema, strict, report)?;
            body.insert(
                "response_format".into(),
                json!({ "type": "json_schema", "json_schema": schema }),
            );
        }
    }
    put(body, "verbosity", value(verbosity));
    if let Some(parts) = value(prediction) {
        body.insert(
            "prediction".into(),
            json!({ "type": "content", "content": system_content(parts)? }),
        );
    }
    lose(
        is_set(&mime_type),
        "output.mime_type",
        "target has no output media type",
        report,
    );
    lose(
        is_set(&image),
        "output.image",
        "target cannot generate images",
        report,
    );
    ignore(
        is_set(&include),
        "output.include",
        "only selects extra response details",
        report,
    );
    Ok(())
}

/// Text-only content. A single plain text stays a string, which every compatible
/// server accepts.
fn system_content(parts: Vec<Part>) -> Result<Value> {
    if parts.iter().all(|part| part.cache_control.is_none()) {
        let mut texts = Vec::with_capacity(parts.len());
        for part in parts {
            let Content::Text(text) = part.body else {
                return Err(error("instructions", "only text is supported"));
            };
            texts.push(text);
        }
        return Ok(texts.join("\n").into());
    }
    parts
        .into_iter()
        .map(|part| match part.body {
            Content::Text(text) => Ok(text_part(text, part.cache_control.as_ref())),
            _ => Err(error("instructions", "only text is supported")),
        })
        .collect::<Result<Vec<_>>>()
        .map(Value::Array)
}

fn text_part(text: String, cache: Option<&CacheControl>) -> Value {
    let mut part = json!({ "type": "text", "text": text });
    if let Some(cache) = cache {
        part["prompt_cache_breakpoint"] = breakpoint(cache);
    }
    part
}

/// Chat keeps reasoning, text and calls of one turn in separate fields.
#[derive(Default)]
struct Assistant {
    name: Option<String>,
    reasoning: Vec<String>,
    details: Vec<Value>,
    content: Vec<Value>,
    refusal: Option<String>,
    calls: Vec<Value>,
}

/// Only an upstream that issued details before is known to accept them.
fn issued(sealed: Option<Sealed>) -> Option<(&'static str, String)> {
    let sealed = sealed?;
    if sealed.source.issuer.as_deref() != Some(CHAT.as_str()) {
        return None;
    }
    let format = [
        (Dialect::Claude, "anthropic-claude-v1"),
        (Dialect::Gemini, "google-gemini-v1"),
        (Dialect::OpenAiResponses, "openai-responses-v1"),
    ]
    .into_iter()
    .find(|(dialect, _)| dialect.as_str() == sealed.source.format)?
    .1;
    Some((format, String::from_utf8(sealed.value.into()).ok()?))
}

impl Assistant {
    fn close(&mut self, messages: &mut Vec<Value>, report: &mut Report) {
        let turn = std::mem::take(self);
        if turn.content.is_empty() && turn.calls.is_empty() && turn.refusal.is_none() {
            lose(
                !turn.reasoning.is_empty(),
                "items.reasoning",
                "a turn with only reasoning has no Chat message",
                report,
            );
            return;
        }
        let mut message = Map::new();
        message.insert("role".into(), "assistant".into());
        put(&mut message, "name", turn.name);
        if !turn.reasoning.is_empty() {
            message.insert("reasoning_content".into(), turn.reasoning.join("\n").into());
        }
        if !turn.details.is_empty() {
            message.insert("reasoning_details".into(), turn.details.into());
        }
        message.insert("content".into(), unwrap_text(turn.content));
        put(&mut message, "refusal", turn.refusal);
        if !turn.calls.is_empty() {
            message.insert("tool_calls".into(), turn.calls.into());
        }
        messages.push(message.into());
    }

    fn detail(&mut self, mut detail: Value, id: Option<&str>) {
        detail["index"] = self.details.len().into();
        if let Some(id) = id {
            detail["id"] = id.into();
        }
        self.details.push(detail);
    }

    fn thought(&mut self, id: Option<String>, thought: Thought, report: &mut Report) {
        let Thought {
            text,
            summary,
            encrypted,
            redacted,
        } = thought;
        let present = encrypted.is_some() || redacted.is_some();
        let (encrypted, redacted) = (issued(encrypted), issued(redacted));
        lose(
            present && encrypted.is_none() && redacted.is_none(),
            "items.reasoning.signature",
            "target did not issue the reasoning credential",
            report,
        );
        let id = id.as_deref();
        if let Some((format, value)) = encrypted {
            let sealed = format == "openai-responses-v1";
            let raw = text.concat();
            if !sealed || !raw.is_empty() {
                let mut detail = json!({ "type": "reasoning.text", "format": format });
                if !raw.is_empty() {
                    detail["text"] = raw.into();
                }
                if !sealed {
                    detail["signature"] = value.as_str().into();
                }
                self.detail(detail, id);
            }
            for summary in &summary {
                let detail =
                    json!({ "type": "reasoning.summary", "summary": summary, "format": format });
                self.detail(detail, id);
            }
            if sealed {
                let detail =
                    json!({ "type": "reasoning.encrypted", "data": value, "format": format });
                self.detail(detail, id);
            }
        }
        if let Some((format, data)) = redacted {
            let detail = json!({ "type": "reasoning.encrypted", "data": data, "format": format });
            self.detail(detail, id);
        }
        self.reasoning
            .extend(if text.is_empty() { summary } else { text });
    }
}

/// One plain text part becomes a string and no part becomes null.
fn unwrap_text(mut parts: Vec<Value>) -> Value {
    match parts.as_mut_slice() {
        [] => Value::Null,
        [Value::Object(part)]
            if part.len() == 2 && part.get("type").is_some_and(|kind| kind == "text") =>
        {
            part.remove("text").unwrap_or_default()
        }
        _ => Value::Array(parts),
    }
}

fn encode_messages(
    entries: Vec<Entry>,
    messages: &mut Vec<Value>,
    report: &mut Report,
) -> Result<()> {
    let mut assistant = Assistant::default();
    // Media from tool results, sent after the last result of the batch.
    let mut media = Vec::new();
    for entry in entries {
        if !matches!(entry, Entry::Result(_)) {
            flush_media(&mut media, messages);
        }
        match entry {
            Entry::Thought(id, thought) => {
                // New reasoning after a call starts the next model turn.
                if !assistant.calls.is_empty() {
                    assistant.close(messages, report);
                }
                assistant.thought(id, thought, report);
            }
            Entry::Call(call) if call.server => {
                report.loss(
                    "items.server_tool",
                    "earlier hosted tool use cannot be replayed",
                );
            }
            Entry::Call(call) => {
                let present = call.signature.is_some();
                match issued(call.signature) {
                    // The detail names the call it belongs to.
                    Some((format, data)) => {
                        let detail = json!({
                            "type": "reasoning.encrypted", "data": data, "format": format,
                        });
                        assistant.detail(detail, Some(&call.id));
                    }
                    None => lose(
                        present,
                        "items.signature",
                        "target did not issue the signature",
                        report,
                    ),
                }
                assistant.calls.push(match call.input {
                    ToolInput::Text(input) => json!({
                        "id": call.id,
                        "type": "custom",
                        "custom": { "name": call.name, "input": input }
                    }),
                    input => json!({
                        "id": call.id,
                        "type": "function",
                        "function": { "name": call.name, "arguments": arguments_text(input)? }
                    }),
                });
            }
            Entry::Result(reply) if reply.server => {}
            Entry::Result(reply) => {
                assistant.close(messages, report);
                lose(
                    reply.is_error == Some(true),
                    "items.tool_result.is_error",
                    "target has no error flag; the content is unchanged",
                    report,
                );
                let mut parts = output_parts(reply.output, CHAT, report)?;
                let mark = take_mark(&mut parts);
                let mut texts = Vec::new();
                for part in parts {
                    match part.body {
                        Content::Text(text) => texts.push(text_part(text, None)),
                        body => {
                            report.loss(
                                "items.tool_result.media",
                                "media moved to a user message after the results",
                            );
                            media.push(encode_part(Part { body, ..part }, report)?);
                        }
                    }
                }
                if let (Some(last), Some(mark)) = (texts.last_mut(), mark) {
                    last["prompt_cache_breakpoint"] = breakpoint(&mark);
                }
                let content = match unwrap_text(texts) {
                    Value::Null => "".into(),
                    content => content,
                };
                messages.push(json!({
                    "role": "tool",
                    "tool_call_id": reply.id,
                    "content": content
                }));
            }
            Entry::Message(message) => {
                ignore(
                    message.phase.is_some(),
                    "items.phase",
                    "target does not label message phases",
                    report,
                );
                let role = match message.role {
                    Role::Assistant => {
                        encode_assistant(message.name, message.content, &mut assistant, report);
                        continue;
                    }
                    Role::System => "system",
                    Role::Developer => "developer",
                    Role::User | Role::Tool | Role::Function => "user",
                };
                assistant.close(messages, report);
                let mut out = Map::new();
                out.insert("role".into(), role.into());
                put(&mut out, "name", message.name);
                let content = if role == "user" {
                    let parts = message.content.into_iter();
                    unwrap_text(
                        parts
                            .map(|part| encode_part(part, report))
                            .collect::<Result<_>>()?,
                    )
                } else {
                    system_content(message.content)?
                };
                out.insert("content".into(), content);
                messages.push(out.into());
            }
            Entry::Compaction { .. } | Entry::CompactionTrigger => {
                return Err(error("items.compaction", "target has no compaction item"));
            }
        }
    }
    flush_media(&mut media, messages);
    assistant.close(messages, report);
    Ok(())
}

fn flush_media(media: &mut Vec<Value>, messages: &mut Vec<Value>) {
    if !media.is_empty() {
        messages.push(json!({ "role": "user", "content": std::mem::take(media) }));
    }
}

fn encode_assistant(
    name: Option<String>,
    parts: Vec<Part>,
    assistant: &mut Assistant,
    report: &mut Report,
) {
    lose(
        !assistant.calls.is_empty(),
        "items.order",
        "text after a tool call is placed before it",
        report,
    );
    assistant.name = assistant.name.take().or(name);
    for part in parts {
        match part.body {
            Content::Text(text) => {
                assistant
                    .content
                    .push(text_part(text, part.cache_control.as_ref()));
            }
            Content::Refusal(refusal) => match &mut assistant.refusal {
                Some(old) => old.push_str(&refusal),
                empty => *empty = Some(refusal),
            },
            _ => report.loss("items.media", "assistant messages carry only text"),
        }
    }
}

fn encode_part(part: Part, report: &mut Report) -> Result<Value> {
    let cache = part.cache_control;
    let mut out = match part.body {
        Content::Text(text) => return Ok(text_part(text, cache.as_ref())),
        Content::Refusal(refusal) => return Ok(text_part(refusal, cache.as_ref())),
        Content::Media(attachment) => {
            let attachment = *attachment;
            lose(
                attachment.video.is_some() || attachment.resolution.is_some(),
                "items.media.processing",
                "target has no media processing options",
                report,
            );
            let kind = media::kind(&attachment.media);
            match (kind, media::form(attachment.media, "items.media")?) {
                (Kind::Image, Form::Inline { mime, data }) => {
                    image(media::data_url(&mime, &data), attachment.detail)
                }
                (Kind::Image, Form::Uri { uri, .. }) => image(uri, attachment.detail),
                (Kind::Audio, Form::Inline { mime, data }) => {
                    let format = match media::essence(&mime) {
                        "audio/wav" | "audio/x-wav" | "audio/wave" => "wav",
                        "audio/mpeg" | "audio/mp3" => "mp3",
                        _ => {
                            return Err(error(
                                "items.media",
                                "target accepts only WAV and MP3 audio",
                            ));
                        }
                    };
                    json!({
                        "type": "input_audio",
                        "input_audio": {
                            "data": crate::generation::request::base64::encode(&data),
                            "format": format
                        }
                    })
                }
                // Chat files are PDFs. Plain text reads the same as a text part.
                (Kind::Document, Form::Inline { mime, data }) if mime.starts_with("text/") => {
                    report.loss("items.media", "text document converted to plain text");
                    text_part(String::from_utf8_lossy(&data).into_owned(), None)
                }
                (Kind::Document, Form::Inline { mime, data }) => {
                    let name = attachment
                        .filename
                        .or(attachment.title)
                        .unwrap_or_else(|| media::default_name(&mime).into());
                    json!({
                        "type": "file",
                        "file": { "filename": name, "file_data": media::data_url(&mime, &data) }
                    })
                }
                (Kind::Document, Form::File { id, .. }) => {
                    json!({ "type": "file", "file": { "file_id": id } })
                }
                _ => {
                    return Err(error(
                        "items.media",
                        "target has no part for this media source",
                    ));
                }
            }
        }
        _ => {
            return Err(error(
                "items.content",
                "target has no part for this content",
            ));
        }
    };
    if let Some(cache) = &cache {
        out["prompt_cache_breakpoint"] = breakpoint(cache);
    }
    Ok(out)
}

fn image(url: String, detail: Option<String>) -> Value {
    let mut image = json!({ "url": url });
    if let Some(detail) = detail {
        image["detail"] = detail.into();
    }
    json!({ "type": "image_url", "image_url": image })
}

fn encode_search(tool: Tool, report: &mut Report) -> Result<Value> {
    let ToolKind::WebSearch {
        allowed_domains,
        blocked_domains,
        context_size,
        max_uses,
        location,
    } = tool.kind
    else {
        return Ok(json!({}));
    };
    if !allowed_domains.is_empty() || !blocked_domains.is_empty() {
        return Err(error(
            "tools.web_search",
            "target cannot restrict search domains",
        ));
    }
    lose(
        max_uses.is_some(),
        "tools.web_search.max_uses",
        "target has no search limit",
        report,
    );
    let mut out = Map::new();
    put(&mut out, "search_context_size", context_size);
    if let Some(location) = location {
        let place = tools::encode_location(location);
        let location = json!({ "type": "approximate", "approximate": place });
        out.insert("user_location".into(), location);
    }
    Ok(out.into())
}

fn encode_tool(name: &str, tool: Tool, report: &mut Report) -> Result<Option<Value>> {
    ignore(
        tool.cache_control.is_some(),
        "tools.cache_control",
        "only affects cost",
        report,
    );
    lose(
        tool.defer_loading == Some(true),
        "tools.defer_loading",
        "deferred tools are declared up front",
        report,
    );
    Ok(Some(match tool.kind {
        ToolKind::Function {
            parameters,
            strict,
            response_schema,
            examples,
        } => {
            lose(
                response_schema.is_some() || !examples.is_empty(),
                "tools.examples",
                "target has no examples or result schema",
                report,
            );
            let mut out = Map::new();
            out.insert("name".into(), name.into());
            put(&mut out, "description", tool.description);
            // Without a schema the function takes no arguments, as in strict mode.
            if is_set(&parameters) || controls::is_true(&strict) {
                let schema = tools::parameters(&parameters, &strict)?;
                let strict = tools::openai_strict(&schema, strict, "tools.strict", report);
                put(&mut out, "strict", strict);
                out.insert("parameters".into(), schema);
            }
            json!({ "type": "function", "function": out })
        }
        ToolKind::Custom { grammar } => {
            let mut out = Map::new();
            out.insert("name".into(), name.into());
            put(&mut out, "description", tool.description);
            if let Some(grammar) = grammar {
                out.insert(
                    "format".into(),
                    json!({
                        "type": "grammar",
                        "grammar": { "syntax": grammar.syntax, "definition": grammar.definition }
                    }),
                );
            }
            json!({ "type": "custom", "custom": out })
        }
        _ => {
            report.loss(
                "tools",
                "target has no equivalent of this hosted or built-in tool",
            );
            return Ok(None);
        }
    }))
}

fn encode_choice(choice: Choice) -> Value {
    let name = |tool: Declared| {
        let mut out = json!({ "type": tool.kind });
        out[&tool.kind] = json!({ "name": tool.name });
        out
    };
    match choice {
        Choice::Auto => "auto".into(),
        Choice::None => "none".into(),
        Choice::Required => "required".into(),
        Choice::Named(tool) => name(tool),
        Choice::Allowed { required, tools } => json!({
            "type": "allowed_tools",
            "allowed_tools": {
                "mode": if required { "required" } else { "auto" },
                "tools": tools.into_iter().map(name).collect::<Vec<_>>()
            }
        }),
    }
}
