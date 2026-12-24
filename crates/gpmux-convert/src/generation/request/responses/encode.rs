use super::tools as declarations;
use crate::generation::{
    Report, error,
    request::{
        Result,
        chat::cache_options,
        controls::{
            self, Thinking, breakpoint, is_set, lose, output_limit, reject_continuation,
            service_tier, single_candidate, unseal,
        },
        fields::{put, value},
        history::{Entry, History, arguments_text, output_parts},
        media::{self, Form, Kind},
        tools,
    },
};
use gpmux_ir::generation::{
    Citation, CitationSource, Content, Context, ContextEdit, Continuation, Field, Format, Input,
    OutputConfig, Part, Role, Sampling, StreamOptions, Thought, ToolInput, Truncation, Unit,
};
use gpmux_protocol::Dialect;
use serde_json::{Map, Value, json};

const RESPONSES: Dialect = Dialect::OpenAiResponses;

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
    let mut body = Map::new();
    put(&mut body, "model", model);
    match continuation {
        Field::Value(Continuation::PreviousResponse(id)) => {
            put(&mut body, "previous_response_id", Some(id));
        }
        Field::Value(Continuation::Conversation(id)) => put(&mut body, "conversation", Some(id)),
        other => reject_continuation(other)?,
    }
    if let Field::Value(agents) = multi_agent {
        let mut out = json!({ "enabled": agents.enabled });
        if let Some(limit) = agents.max_concurrent_subagents {
            out["max_concurrent_subagents"] = limit.into();
        }
        body.insert("multi_agent".into(), out);
    }
    lose(
        !safety.is_empty(),
        "safety",
        "target has no safety thresholds",
        report,
    );

    let limit = output_limit(&sampling, report);
    let mut history = History::new(RESPONSES, instructions, items, report)?;
    let mut thinking = Thinking::new(history.reasoning.take().map_or(reasoning, Field::Value));
    let mut items = Vec::with_capacity(history.entries.len() + 1);
    if !history.system.is_empty() {
        // Newer models append `instructions` after the input, behind every cache mark.
        // A leading developer message keeps the prefix cacheable on all of them.
        let content = content(std::mem::take(&mut history.system), "input_text", report)?;
        items.push(json!({ "type": "message", "role": "developer", "content": content }));
    }
    for entry in std::mem::take(&mut history.entries) {
        items.extend(encode_entry(entry, report)?);
    }
    body.insert("input".into(), items.into());

    let mut include = encode_sampling(sampling, limit, &mut body, report)?;
    if thinking.encrypted {
        include.push("reasoning.encrypted_content".into());
    }
    let effort = thinking.openai_effort(limit, report);
    let mut reasoning = Map::new();
    if let Some(effort) = effort {
        // Custom levels are integers on this wire.
        let effort = match effort.parse::<u64>() {
            Ok(level) => level.into(),
            Err(_) => effort.into(),
        };
        reasoning.insert("effort".into(), effort);
    }
    let summary = thinking
        .summary
        .or_else(|| (thinking.show == Some(true)).then(|| "auto".into()));
    put(&mut reasoning, "summary", summary);
    if !reasoning.is_empty() {
        body.insert("reasoning".into(), reasoning.into());
    }

    include.extend(encode_output(output, &mut body, report)?);
    if !include.is_empty() {
        body.insert("include".into(), include.into());
    }
    encode_context(context, &mut body, report)?;

    let (list, declared) = declarations::encode(history.tools(tools, report), report)?;
    let choice = tools::choice(tool_choice, RESPONSES, &declared, report);
    if !list.is_empty() {
        body.insert("tools".into(), list.into());
        put(&mut body, "parallel_tool_calls", value(parallel_tool_calls));
        put(&mut body, "max_tool_calls", value(max_tool_calls));
    }
    put(
        &mut body,
        "tool_choice",
        choice.map(declarations::encode_choice),
    );

    put(&mut body, "stream", value(stream));
    // Usage always arrives with the final event, so only obfuscation is a choice.
    if let Field::Value(StreamOptions {
        include_usage: _,
        include_obfuscation: Field::Value(obfuscate),
    }) = stream_options
    {
        body.insert(
            "stream_options".into(),
            json!({ "include_obfuscation": obfuscate }),
        );
    }
    put(&mut body, "background", value(background));
    put(&mut body, "store", value(store));
    put(
        &mut body,
        "service_tier",
        service_tier(tier, RESPONSES, report),
    );
    put(&mut body, "user", value(user));
    put(&mut body, "safety_identifier", value(safety_identifier));
    put(
        &mut body,
        "metadata",
        value(metadata).map(controls::metadata),
    );
    Ok(Value::Object(body))
}

/// Returns the extra response fields that the sampling controls ask for.
fn encode_sampling(
    sampling: Sampling,
    limit: Option<u64>,
    body: &mut Map<String, Value>,
    report: &mut Report,
) -> Result<Vec<String>> {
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
    single_candidate(candidates)?;
    put(body, "max_output_tokens", limit);
    put(body, "temperature", value(temperature));
    put(body, "top_p", value(top_p));
    put(body, "top_logprobs", value(top_logprobs));
    for (present, field) in [
        (is_set(&top_k), "sampling.top_k"),
        (is_set(&seed), "sampling.seed"),
        (is_set(&stop), "sampling.stop"),
        (is_set(&frequency_penalty), "sampling.frequency_penalty"),
        (is_set(&presence_penalty), "sampling.presence_penalty"),
        (is_set(&logit_bias), "sampling.logit_bias"),
    ] {
        lose(
            present,
            field,
            "target has no such sampling control",
            report,
        );
    }
    Ok(if controls::is_true(&logprobs) {
        vec!["message.output_text.logprobs".into()]
    } else {
        Vec::new()
    })
}

fn encode_output(
    output: OutputConfig,
    body: &mut Map<String, Value>,
    report: &mut Report,
) -> Result<Vec<String>> {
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
    controls::text_output(modalities, report)?;
    let mut text = Map::new();
    match value(format) {
        None | Some(Format::Text) => {}
        Some(Format::JsonObject) => {
            text.insert("format".into(), json!({ "type": "json_object" }));
        }
        Some(Format::JsonSchema {
            name,
            description,
            schema,
            strict,
        }) => {
            let mut schema = tools::openai_schema(name, description, &schema, strict, report)?;
            schema.insert("type".into(), "json_schema".into());
            text.insert("format".into(), schema.into());
        }
    }
    put(&mut text, "verbosity", value(verbosity));
    if !text.is_empty() {
        body.insert("text".into(), text.into());
    }
    for (present, field) in [
        (is_set(&mime_type), "output.mime_type"),
        (is_set(&audio), "output.audio"),
        (is_set(&image), "output.image"),
        (is_set(&prediction), "output.prediction"),
    ] {
        lose(present, field, "target has no such output control", report);
    }
    Ok(value(include).unwrap_or_default())
}

fn encode_context(
    context: Context,
    body: &mut Map<String, Value>,
    report: &mut Report,
) -> Result<()> {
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
    put(body, "prompt_cache_key", value(cache_key));
    put(body, "prompt_cache_retention", value(cache_retention));
    if let Some(cache) = value(cache_control) {
        body.insert("prompt_cache_options".into(), cache_options(&cache, true));
    }
    put(
        body,
        "truncation",
        value(truncation).map(|mode| match mode {
            Truncation::Auto => "auto",
            Truncation::Disabled => "disabled",
        }),
    );
    // Compaction output can only be replayed by the upstream that wrote it, and the
    // client speaks another protocol.
    for edit in value(edits).into_iter().flatten() {
        report.loss(
            match edit {
                ContextEdit::Compact { .. } => "context.edits.compact",
                ContextEdit::ClearToolUses { .. } => "context.edits.clear_tool_uses",
                ContextEdit::ClearThinking { .. } => "context.edits.clear_thinking",
            },
            "server-side context editing is not carried across protocols",
        );
    }
    if let Some(prompt) = value(prompt) {
        let mut variables = Map::new();
        for (name, part) in prompt.variables {
            variables.insert(name, encode_part(part, "input_text", report)?);
        }
        let mut out = json!({ "id": prompt.id, "variables": variables });
        if let Some(version) = prompt.version {
            out["version"] = version.into();
        }
        body.insert("prompt".into(), out);
    }
    lose(
        is_set(&cached_content),
        "context.cached_content",
        "cached content belongs to the upstream that made it",
        report,
    );
    lose(
        is_set(&container),
        "context.container",
        "containers belong to the upstream that made them",
        report,
    );
    Ok(())
}

fn encode_entry(entry: Entry, report: &mut Report) -> Result<Option<Value>> {
    Ok(Some(match entry {
        Entry::Message(message) => {
            let assistant = matches!(message.role, Role::Assistant);
            lose(
                message.name.is_some(),
                "items.name",
                "target messages have no participant name",
                report,
            );
            let role = match message.role {
                Role::System => "system",
                Role::Developer => "developer",
                Role::Assistant => "assistant",
                Role::User | Role::Tool | Role::Function => "user",
            };
            let mut out = Map::new();
            out.insert("type".into(), "message".into());
            out.insert("role".into(), role.into());
            if assistant {
                let mut parts = message.content;
                let count = parts.len();
                parts.retain(|part| matches!(part.body, Content::Text(_) | Content::Refusal(_)));
                lose(
                    parts.len() < count,
                    "items.media",
                    "assistant messages carry only text",
                    report,
                );
                if parts.is_empty() {
                    return Ok(None);
                }
                out.insert("status".into(), "completed".into());
                put(&mut out, "phase", message.phase);
                out.insert(
                    "content".into(),
                    content(parts, "output_text", report)?.into(),
                );
            } else {
                out.insert(
                    "content".into(),
                    content(message.content, "input_text", report)?.into(),
                );
            }
            out.into()
        }
        Entry::Thought(id, thought) => return Ok(encode_thought(id, thought, report)),
        Entry::Call(call) if call.server => {
            report.loss(
                "items.server_tool",
                "earlier hosted tool use cannot be replayed",
            );
            return Ok(None);
        }
        Entry::Call(call) => {
            lose(
                call.signature.is_some(),
                "items.signature",
                "signature belongs to another protocol",
                report,
            );
            let mut out = Map::new();
            out.insert("call_id".into(), call.id.into());
            out.insert("name".into(), call.name.into());
            put(&mut out, "namespace", call.namespace);
            if let ToolInput::Text(input) = call.input {
                out.insert("type".into(), "custom_tool_call".into());
                out.insert("input".into(), input.into());
            } else {
                out.insert("type".into(), "function_call".into());
                out.insert("arguments".into(), arguments_text(call.input)?.into());
            }
            out.into()
        }
        Entry::Result(reply) if reply.server => return Ok(None),
        Entry::Result(reply) => {
            lose(
                reply.is_error == Some(true),
                "items.tool_result.is_error",
                "target has no error flag; the content is unchanged",
                report,
            );
            let mut parts = output_parts(reply.output, RESPONSES, report)?;
            let output = match parts.as_mut_slice() {
                [] => "".into(),
                [
                    Part {
                        body: Content::Text(text),
                        cache_control: None,
                        ..
                    },
                ] => std::mem::take(text).into(),
                _ => Value::Array(content(parts, "input_text", report)?),
            };
            let kind = if reply.custom {
                "custom_tool_call_output"
            } else {
                "function_call_output"
            };
            json!({ "type": kind, "call_id": reply.id, "output": output })
        }
        Entry::Compaction { encrypted, .. } => {
            json!({ "type": "compaction", "encrypted_content": encrypted })
        }
        Entry::CompactionTrigger => json!({ "type": "compaction_trigger" }),
    }))
}

/// Without its ciphertext a reasoning item cannot be replayed. Its text must not become
/// something the assistant said.
fn encode_thought(id: Option<String>, thought: Thought, report: &mut Report) -> Option<Value> {
    let Thought {
        text,
        summary,
        encrypted,
        redacted: _,
    } = thought;
    let Some(encrypted) = unseal(encrypted, RESPONSES) else {
        report.loss(
            "items.reasoning",
            "reasoning without a credential of the target is not replayed",
        );
        return None;
    };
    let mut out = Map::new();
    out.insert("type".into(), "reasoning".into());
    put(&mut out, "id", id);
    let summary: Vec<_> = summary
        .into_iter()
        .map(|text| json!({ "type": "summary_text", "text": text }))
        .collect();
    out.insert("summary".into(), summary.into());
    if !text.is_empty() {
        let text: Vec<_> = text
            .into_iter()
            .map(|text| json!({ "type": "reasoning_text", "text": text }))
            .collect();
        out.insert("content".into(), text.into());
    }
    out.insert("encrypted_content".into(), encrypted.into());
    Some(out.into())
}

fn content(parts: Vec<Part>, text_type: &str, report: &mut Report) -> Result<Vec<Value>> {
    parts
        .into_iter()
        .map(|part| encode_part(part, text_type, report))
        .collect()
}

fn encode_part(part: Part, text_type: &str, report: &mut Report) -> Result<Value> {
    let Part {
        body,
        signature: _,
        cache_control,
        citations,
    } = part;
    let mut out = match body {
        Content::Text(text) if text_type == "output_text" => {
            let annotations: Vec<_> = citations
                .into_iter()
                .filter_map(|citation| annotation(citation, &text, report))
                .collect();
            // Output text has no cache mark of its own.
            lose(
                cache_control.is_some(),
                "items.cache_control",
                "assistant text cannot be marked for caching",
                report,
            );
            return Ok(json!({
                "type": "output_text",
                "text": text,
                "annotations": annotations,
                "logprobs": []
            }));
        }
        Content::Text(text) => json!({ "type": text_type, "text": text }),
        Content::Refusal(refusal) if text_type == "output_text" => {
            return Ok(json!({ "type": "refusal", "refusal": refusal }));
        }
        Content::Refusal(refusal) => json!({ "type": text_type, "text": refusal }),
        Content::Media(attachment) => {
            let attachment = *attachment;
            lose(
                attachment.video.is_some() || attachment.resolution.is_some(),
                "items.media.processing",
                "target has no media processing options",
                report,
            );
            let kind = media::kind(&attachment.media);
            let form = media::form(attachment.media, "items.media")?;
            encode_media(
                kind,
                form,
                attachment.filename.or(attachment.title),
                attachment.detail,
            )?
        }
        _ => {
            return Err(error(
                "items.content",
                "target has no part for this content",
            ));
        }
    };
    if let Some(cache) = &cache_control {
        out["prompt_cache_breakpoint"] = breakpoint(cache);
    }
    Ok(out)
}

fn encode_media(
    kind: Kind,
    form: Form,
    name: Option<String>,
    detail: Option<String>,
) -> Result<Value> {
    let mut out = Map::new();
    let (part, url, inline) = match kind {
        Kind::Image => ("input_image", "image_url", "image_url"),
        Kind::Audio => ("input_audio", "audio_url", "audio_url"),
        Kind::Document => ("input_file", "file_url", "file_data"),
        Kind::Video => {
            let Form::File { id, .. } = form else {
                return Err(error("items.media", "target reads video only from files"));
            };
            return Ok(json!({
                "type": "input_video_reference",
                "execution": "server",
                "file_id": id
            }));
        }
    };
    out.insert("type".into(), part.into());
    match form {
        Form::Inline { mime, data } => {
            out.insert(inline.into(), media::data_url(&mime, &data).into());
            if kind == Kind::Document {
                let name = name.unwrap_or_else(|| media::default_name(&mime).into());
                out.insert("filename".into(), name.into());
            }
        }
        Form::Uri { uri, .. } => {
            out.insert(url.into(), uri.into());
        }
        Form::File { id, .. } => {
            out.insert("file_id".into(), id.into());
        }
    }
    match kind {
        // Images require a detail level.
        Kind::Image => put(
            &mut out,
            "detail",
            Some(detail.unwrap_or_else(|| "auto".into())),
        ),
        _ => put(&mut out, "detail", detail),
    }
    Ok(out.into())
}

/// Only web citations are self-contained. Other sources refer to files or documents of
/// the original request.
fn annotation(citation: Citation, text: &str, report: &mut Report) -> Option<Value> {
    let Citation {
        target,
        source,
        quoted_text: _,
    } = citation;
    let CitationSource::Url { url, title } = source else {
        report.loss(
            "items.citations",
            "citation source is not available to the target",
        );
        return None;
    };
    let (start, end) = match target {
        Some(span) if matches!(span.unit, Unit::Character) => (span.start, span.end),
        Some(span) if matches!(span.unit, Unit::Utf8Byte) => {
            let count = |end: u64| {
                let end = usize::try_from(end).ok()?;
                Some(text.get(..end)?.chars().count() as u64)
            };
            // An offset outside the text widens the citation to all of it.
            count(span.start)
                .zip(count(span.end))
                .unwrap_or_else(|| (0, text.chars().count() as u64))
        }
        // Claude cites with a whole text block.
        _ => (0, text.chars().count() as u64),
    };
    Some(json!({
        "type": "url_citation",
        "start_index": start,
        "end_index": end,
        "url": url,
        "title": title.unwrap_or_default()
    }))
}
