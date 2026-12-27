use crate::generation::{
    Report,
    request::{
        Result,
        controls::{
            decode_breakpoint, decode_cache_options, json_bytes, part, seal, set_effort, text,
        },
        fields::{Fields, Path, field, parse},
        history::{item, message},
        media, tools,
    },
};
use gyrcora_ir::generation::{
    AudioConfig, Content, Context, Execution, Field, Format, Grammar, Input, Item, ItemBody,
    Modality, OutputConfig, Part, Reasoning, Role, Sampling, StreamOptions, Thought, Tool,
    ToolCall, ToolChoice, ToolClass, ToolInput, ToolKind, ToolOutput, ToolResult, ToolSelector,
};
use gyrcora_protocol::Dialect;
use serde_json::Value;

/// `format` values in `reasoning_details` name the protocol that issued the data.
const FORMATS: [(&str, Dialect); 3] = [
    ("anthropic-claude-v1", Dialect::Claude),
    ("google-gemini-v1", Dialect::Gemini),
    ("openai-responses-v1", Dialect::OpenAiResponses),
];

pub(in crate::generation::request) fn decode(body: Value, report: &mut Report) -> Result<Input> {
    let root = Path::Root;
    let mut body = Fields::new(body, &root)?;
    let mut items = Vec::new();
    let at = root.key("messages");
    for (index, message) in body.array("messages")?.into_iter().enumerate() {
        decode_message(message, &at.index(index), &mut items, report)?;
    }

    let mut declared = Vec::new();
    let at = root.key("tools");
    for (index, tool) in body.array("tools")?.into_iter().enumerate() {
        declared.extend(decode_tool(tool, &at.index(index), report)?);
    }
    let at = root.key("functions");
    for (index, function) in body.array("functions")?.into_iter().enumerate() {
        declared.push(decode_function(function, &at.index(index), report)?);
    }
    if let Some(options) = body.take("web_search_options") {
        let at = root.key("web_search_options");
        let mut options = Fields::new(options, &at)?;
        let mut search = tools::web_search(options.get("search_context_size")?);
        if let ToolKind::WebSearch { location, .. } = &mut search {
            *location = tools::location(&mut options);
        }
        options.finish(report);
        declared.push(tools::tool("web_search", search, Execution::Server));
    }
    let tool_choice = match (body.take("tool_choice"), body.take("function_call")) {
        (Some(choice), _) => Field::Value(decode_choice(choice, &root.key("tool_choice"), report)?),
        (None, Some(choice)) => {
            Field::Value(decode_choice(choice, &root.key("function_call"), report)?)
        }
        (None, None) => Field::Absent,
    };

    let mut reasoning = Reasoning::default();
    let effort = body.take("reasoning_effort");
    let reasoning = if effort.is_some() {
        set_effort(&mut reasoning, effort, &root.key("reasoning_effort"))?;
        Field::Value(reasoning)
    } else {
        Field::Absent
    };

    let output = decode_output(&mut body, report)?;
    let stream_options = match body.take("stream_options") {
        None => Field::Absent,
        Some(options) => {
            let at = root.key("stream_options");
            let mut options = Fields::new(options, &at)?;
            let out = StreamOptions {
                include_usage: options.field("include_usage")?,
                include_obfuscation: options.field("include_obfuscation")?,
            };
            options.finish(report);
            Field::Value(out)
        }
    };
    body.lost(
        &["moderation"],
        "moderation of the request and answer is not carried across protocols",
        report,
    );

    let input = Input {
        model: body.get("model")?,
        instructions: Field::Absent,
        items: Field::Value(items),
        multi_agent: Field::Absent,
        continuation: Field::Absent,
        context: Context {
            cache_key: body.field("prompt_cache_key")?,
            cache_retention: body.field("prompt_cache_retention")?,
            cache_control: decode_cache_options(&mut body, report)?,
            ..Context::default()
        },
        sampling: Sampling {
            candidates: body.field("n")?,
            max_output_tokens: body.field("max_tokens")?,
            max_completion_tokens: body.field("max_completion_tokens")?,
            temperature: body.field("temperature")?,
            top_p: body.field("top_p")?,
            top_k: Field::Absent,
            seed: body.field("seed")?,
            stop: match body.take("stop") {
                None => Field::Absent,
                Some(Value::String(stop)) => Field::Value(vec![stop]),
                Some(stop) => Field::Value(parse(stop, &root.key("stop"))?),
            },
            frequency_penalty: body.field("frequency_penalty")?,
            presence_penalty: body.field("presence_penalty")?,
            logit_bias: body.field("logit_bias")?,
            logprobs: body.field("logprobs")?,
            top_logprobs: body.field("top_logprobs")?,
        },
        reasoning,
        output,
        tools: field(Some(declared).filter(|tools| !tools.is_empty())),
        tool_choice,
        parallel_tool_calls: body.field("parallel_tool_calls")?,
        max_tool_calls: Field::Absent,
        safety: Vec::new(),
        stream: body.field("stream")?,
        stream_options,
        background: Field::Absent,
        store: body.field("store")?,
        service_tier: body.field("service_tier")?,
        user: body.field("user")?,
        safety_identifier: body.field("safety_identifier")?,
        metadata: body.field("metadata")?,
    };
    body.finish(report);
    Ok(input)
}

fn decode_output(body: &mut Fields<'_>, report: &mut Report) -> Result<OutputConfig> {
    let at = body.at;
    let mut output = OutputConfig {
        verbosity: body.field("verbosity")?,
        ..OutputConfig::default()
    };
    if let Some(modalities) = body.get::<Vec<String>>("modalities")? {
        let modalities = modalities
            .into_iter()
            .map(|modality| match modality.as_str() {
                "text" => Ok(Modality::Text),
                "audio" => Ok(Modality::Audio),
                "image" => Ok(Modality::Image),
                _ => Err(at.key("modalities").error("unknown output modality")),
            })
            .collect::<Result<_>>()?;
        output.modalities = Field::Value(modalities);
    }
    if let Some(audio) = body.take("audio") {
        let at = at.key("audio");
        let mut audio = Fields::new(audio, &at)?;
        let voice = match audio.take("voice") {
            Some(Value::Object(mut custom)) => match custom.remove("id") {
                Some(Value::String(id)) => Some(id),
                _ => return Err(at.key("voice").error("expected a voice ID")),
            },
            Some(voice) => Some(parse(voice, &at.key("voice"))?),
            None => None,
        };
        output.audio = Field::Value(AudioConfig {
            voice,
            speakers: Default::default(),
            language: None,
            format: audio.get("format")?,
            sample_rate_hz: None,
            bit_rate: None,
        });
        audio.finish(report);
    }
    if let Some(prediction) = body.take("prediction") {
        let at = at.key("prediction");
        let mut prediction = Fields::new(prediction, &at)?;
        prediction.take("type");
        let parts = content(&mut prediction, report)?;
        prediction.finish(report);
        output.prediction = Field::Value(parts);
    }
    if let Some(format) = body.take("response_format") {
        let at = at.key("response_format");
        let mut format = Fields::new(format, &at)?;
        let kind: String = format.required("type")?;
        output.format = Field::Value(match kind.as_str() {
            "text" => Format::Text,
            "json_object" => Format::JsonObject,
            "json_schema" => {
                let at = at.key("json_schema");
                let mut schema = Fields::new(format.required("json_schema")?, &at)?;
                let out = Format::JsonSchema {
                    name: schema.get("name")?,
                    description: schema.get("description")?,
                    // An omitted schema accepts any object.
                    schema: json_bytes(
                        &schema
                            .take("schema")
                            .unwrap_or_else(|| serde_json::json!({ "type": "object" })),
                    ),
                    strict: schema.field("strict")?,
                };
                schema.finish(report);
                out
            }
            _ => return Err(at.key("type").error("unknown response format")),
        });
        format.finish(report);
    }
    Ok(output)
}

fn decode_message(
    value: Value,
    at: &Path<'_>,
    items: &mut Vec<Item>,
    report: &mut Report,
) -> Result<()> {
    let mut fields = Fields::new(value, at)?;
    let role: String = fields.required("role")?;
    let role = match role.as_str() {
        "system" => Role::System,
        "developer" => Role::Developer,
        "user" => Role::User,
        "assistant" => {
            decode_assistant(&mut fields, items, report)?;
            fields.finish(report);
            return Ok(());
        }
        "tool" | "function" => {
            let parts = content(&mut fields, report)?;
            items.push(item(ItemBody::ToolResult(ToolResult {
                call_id: fields.get("tool_call_id")?,
                // The legacy function role identifies the call by name only.
                tool: fields.get("name")?.map(tools::tool_name),
                is_error: None,
                output: output(parts),
                signature: None,
            })));
            fields.finish(report);
            return Ok(());
        }
        _ => return Err(at.key("role").error("unknown message role")),
    };
    let mut message = message(role, content(&mut fields, report)?);
    message.name = fields.get("name")?;
    fields.finish(report);
    items.push(item(ItemBody::Message(message)));
    Ok(())
}

fn output(mut parts: Vec<Part>) -> ToolOutput {
    match parts.as_mut_slice() {
        [] => ToolOutput::Text(String::new()),
        [
            Part {
                body: Content::Text(text),
                cache_control: None,
                ..
            },
        ] => ToolOutput::Text(std::mem::take(text)),
        _ => ToolOutput::Parts(parts),
    }
}

fn decode_assistant(
    fields: &mut Fields<'_>,
    items: &mut Vec<Item>,
    report: &mut Report,
) -> Result<()> {
    let at = fields.at;
    let first = items.len();
    let content_text: Option<String> = fields.get("reasoning_content")?;
    let reasoning: Option<String> = fields.get("reasoning")?;
    let details = fields.array("reasoning_details")?;
    // Gemini signs calls, and the detail names the call it belongs to.
    let mut signed_calls = Vec::new();
    let mut last = None;
    for (index, detail) in details.into_iter().enumerate() {
        let parent = at.key("reasoning_details");
        decode_detail(
            detail,
            &parent.index(index),
            first,
            items,
            &mut signed_calls,
            &mut last,
            report,
        )?;
    }
    // The plain fields repeat what the details already hold.
    let readable = |item: &Item| {
        matches!(&item.body, ItemBody::Reasoning(thought)
            if thought.text.iter().chain(&thought.summary).any(|text| !text.is_empty()))
    };
    if !items[first..].iter().any(readable)
        && let Some(text) = content_text.or(reasoning).filter(|text| !text.is_empty())
    {
        // Details can hold only the credential of this text.
        let credential = items[first..]
            .iter_mut()
            .find_map(|item| match &mut item.body {
                ItemBody::Reasoning(thought) if thought.encrypted.is_some() => Some(thought),
                _ => None,
            });
        match credential {
            Some(thought) => thought.text = vec![text],
            None => items.insert(
                first,
                item(ItemBody::Reasoning(Thought {
                    text: vec![text],
                    summary: Vec::new(),
                    encrypted: None,
                    redacted: None,
                })),
            ),
        }
    }

    let mut parts = content(fields, report)?;
    if let Some(refusal) = fields.get::<String>("refusal")? {
        parts.push(part(Content::Refusal(refusal)));
    }
    if !parts.is_empty() {
        let mut message = message(Role::Assistant, parts);
        message.name = fields.get("name")?;
        items.push(item(ItemBody::Message(message)));
    }
    fields.lost(
        &["messages.audio"],
        "earlier audio output is held by the upstream that made it",
        report,
    );

    let parent = at.key("tool_calls");
    for (index, call) in fields.array("tool_calls")?.into_iter().enumerate() {
        let mut call = decode_call(call, &parent.index(index), report)?;
        call.signature = signed_calls
            .iter()
            .position(|(id, _)| Some(id) == call.call_id.as_ref())
            .map(|found| seal(Dialect::Gemini, signed_calls.swap_remove(found).1));
        items.push(item(ItemBody::ToolCall(call)));
    }
    if let Some(call) = fields.take("function_call") {
        let at = at.key("function_call");
        let mut call = Fields::new(call, &at)?;
        items.push(item(ItemBody::ToolCall(ToolCall {
            call_id: None,
            tool: tools::tool_name(call.required("name")?),
            execution: Execution::Client,
            input: ToolInput::Arguments(call.required::<String>("arguments")?.into()),
            signature: None,
        })));
        call.finish(report);
    }
    if !signed_calls.is_empty() {
        report.loss(
            "messages.reasoning_details",
            "signatures of calls that are not in the message",
        );
    }
    Ok(())
}

fn decode_detail(
    value: Value,
    at: &Path<'_>,
    first: usize,
    items: &mut Vec<Item>,
    signed_calls: &mut Vec<(String, String)>,
    last: &mut Option<i64>,
    report: &mut Report,
) -> Result<()> {
    let mut detail = Fields::new(value, at)?;
    let kind: String = detail.required("type")?;
    let id: Option<String> = detail.get("id")?;
    let text: Option<String> = detail.get("text")?;
    let signature: Option<String> = detail.get("signature")?;
    let summary: Option<String> = detail.get("summary")?;
    let data: Option<String> = detail.get("data")?;
    let format: Option<String> = detail.get("format")?;
    let index: Option<i64> = detail.get("index")?;
    detail.finish(report);
    let continued = index.is_some() && std::mem::replace(last, index) == index;

    let origin = FORMATS
        .iter()
        .find(|(name, _)| Some(*name) == format.as_deref())
        .map(|(_, dialect)| *dialect);
    // Data of an unnamed or unknown origin cannot be given back to anyone.
    let protect = |value: Option<String>, report: &mut Report| {
        let value = value.filter(|value| !value.is_empty())?;
        if origin.is_none() {
            report.loss(
                "messages.reasoning_details",
                "reasoning credentials of unknown origin",
            );
        }
        Some(seal(origin?, value))
    };
    if kind == "reasoning.encrypted" && origin == Some(Dialect::Gemini) {
        if let Some(data) = data.filter(|data| !data.is_empty()) {
            match id {
                Some(id) => signed_calls.push((id, data)),
                None => items.push(item(ItemBody::Reasoning(Thought {
                    text: Vec::new(),
                    summary: Vec::new(),
                    encrypted: Some(seal(Dialect::Gemini, data)),
                    redacted: None,
                }))),
            }
        }
        return Ok(());
    }

    // OpenAI spreads one reasoning item over several details with the same ID.
    let existing = items[first..]
        .iter_mut()
        .find_map(|item| match &mut item.body {
            ItemBody::Reasoning(thought) if id.is_some() && item.id == id => Some(thought),
            _ => None,
        });
    let mut fresh = Thought {
        text: Vec::new(),
        summary: Vec::new(),
        encrypted: None,
        redacted: None,
    };
    let merged = existing.is_some();
    let thought = existing.unwrap_or(&mut fresh);
    match kind.as_str() {
        "reasoning.text" => {
            thought.text.extend(text);
            if let Some(signature) = protect(signature, report) {
                thought.encrypted = Some(signature);
            }
        }
        // Some clients return the fragments of a stream one by one.
        "reasoning.summary" => match (thought.summary.last_mut(), summary) {
            (Some(all), Some(summary)) if continued => all.push_str(&summary),
            (_, summary) => thought.summary.extend(summary),
        },
        "reasoning.encrypted" if origin == Some(Dialect::Claude) => {
            thought.redacted = protect(data, report);
        }
        "reasoning.encrypted" => thought.encrypted = protect(data, report),
        _ => return Err(at.key("type").error("unknown reasoning detail")),
    }
    if !merged {
        let mut item = item(ItemBody::Reasoning(fresh));
        item.id = id;
        items.push(item);
    }
    Ok(())
}

fn decode_call(value: Value, at: &Path<'_>, report: &mut Report) -> Result<ToolCall> {
    let mut call = Fields::new(value, at)?;
    let id = call.get("id")?;
    let custom = call.get::<String>("type")?.as_deref() == Some("custom");
    let key = if custom { "custom" } else { "function" };
    let inner_at = at.key(key);
    let mut inner = Fields::new(call.required(key)?, &inner_at)?;
    let name = inner.required("name")?;
    let input = if custom {
        ToolInput::Text(inner.required("input")?)
    } else {
        ToolInput::Arguments(inner.get::<String>("arguments")?.unwrap_or_default().into())
    };
    inner.finish(report);
    // Stream position left behind by clients that replay deltas.
    call.take("index");
    call.finish(report);
    Ok(ToolCall {
        call_id: id,
        tool: tools::tool_name(name),
        execution: Execution::Client,
        input,
        signature: None,
    })
}

fn content(fields: &mut Fields<'_>, report: &mut Report) -> Result<Vec<Part>> {
    let at = fields.at.key("content");
    match fields.take("content") {
        None => Ok(Vec::new()),
        Some(Value::String(value)) => Ok(vec![text(value)]),
        Some(Value::Array(parts)) => parts
            .into_iter()
            .enumerate()
            .map(|(index, value)| decode_part(value, &at.index(index), report))
            .collect(),
        Some(_) => Err(at.error("expected text or content parts")),
    }
}

fn decode_part(value: Value, at: &Path<'_>, report: &mut Report) -> Result<Part> {
    let mut fields = Fields::new(value, at)?;
    let kind: String = fields.required("type")?;
    let body = match kind.as_str() {
        "text" => Content::Text(fields.required("text")?),
        "refusal" => Content::Refusal(fields.required("refusal")?),
        "image_url" => {
            let at = at.key("image_url");
            let mut image = Fields::new(fields.required("image_url")?, &at)?;
            let url = image.required("url")?;
            let mut out = media::attachment(media::from_url(url, Some(media::ANY_IMAGE), &at)?);
            out.detail = image.get("detail")?;
            image.finish(report);
            Content::Media(Box::new(out))
        }
        "input_audio" => {
            let at = at.key("input_audio");
            let mut audio = Fields::new(fields.required("input_audio")?, &at)?;
            let format: String = audio.required("format")?;
            let data: String = audio.required("data")?;
            audio.finish(report);
            let mime = match format.as_str() {
                "mp3" => "audio/mpeg".to_owned(),
                other => format!("audio/{other}"),
            };
            Content::Media(Box::new(media::attachment(media::from_base64(
                Some(mime),
                &data,
                &at,
            )?)))
        }
        "file" => {
            let at = at.key("file");
            let mut file = Fields::new(fields.required("file")?, &at)?;
            let filename: Option<String> = file.get("filename")?;
            let mime = filename.as_deref().and_then(media::type_of_name);
            let data: Option<String> = file.get("file_data")?;
            let source = match (data, file.get::<String>("file_id")?) {
                (Some(data), _) if data.starts_with("data:") => media::from_url(data, mime, &at)?,
                (Some(data), _) => media::from_base64(mime.map(Into::into), &data, &at)?,
                (None, Some(id)) => media::file_id(id, mime),
                (None, None) => return Err(at.error("file_data or file_id is required")),
            };
            file.finish(report);
            let mut out = media::attachment(source);
            out.filename = filename;
            Content::Media(Box::new(out))
        }
        _ => return Err(at.key("type").error("unknown content part")),
    };
    let mut out = part(body);
    out.cache_control = decode_breakpoint(&mut fields, report)?;
    fields.finish(report);
    Ok(out)
}

fn decode_tool(value: Value, at: &Path<'_>, report: &mut Report) -> Result<Option<Tool>> {
    let mut fields = Fields::new(value, at)?;
    let kind: String = fields.required("type")?;
    let tool = match kind.as_str() {
        "function" => decode_function(fields.required("function")?, &at.key("function"), report)?,
        "custom" => {
            let at = at.key("custom");
            let mut custom = Fields::new(fields.required("custom")?, &at)?;
            let mut tool = tools::tool(
                custom.required::<String>("name")?,
                ToolKind::Custom { grammar: None },
                Execution::Client,
            );
            tool.description = custom.get("description")?;
            if let Some(format) = custom.take("format") {
                let at = at.key("format");
                let mut format = Fields::new(format, &at)?;
                format.take("type");
                if let Some(grammar) = format.take("grammar") {
                    let at = at.key("grammar");
                    let mut grammar = Fields::new(grammar, &at)?;
                    tool.kind = ToolKind::Custom {
                        grammar: Some(Grammar {
                            syntax: grammar.required("syntax")?,
                            definition: grammar.required("definition")?,
                        }),
                    };
                    grammar.finish(report);
                }
                format.finish(report);
            }
            custom.finish(report);
            tool
        }
        _ => {
            report.loss("tools", "tool type has no counterpart in other protocols");
            return Ok(None);
        }
    };
    fields.finish(report);
    Ok(Some(tool))
}

fn decode_function(value: Value, at: &Path<'_>, report: &mut Report) -> Result<Tool> {
    let mut function = Fields::new(value, at)?;
    let name: String = function.required("name")?;
    let parameters = function.take("parameters");
    let kind = tools::function(parameters, function.field("strict")?);
    let mut tool = tools::tool(name, kind, Execution::Client);
    tool.description = function.get("description")?;
    function.finish(report);
    Ok(tool)
}

fn decode_choice(value: Value, at: &Path<'_>, report: &mut Report) -> Result<ToolChoice> {
    let value = match value {
        Value::String(mode) => {
            return match mode.as_str() {
                "auto" => Ok(ToolChoice::Auto),
                "none" => Ok(ToolChoice::None),
                "required" => Ok(ToolChoice::Required),
                _ => Err(at.error("unknown tool choice")),
            };
        }
        value => value,
    };
    let mut choice = Fields::new(value, at)?;
    let kind: Option<String> = choice.get("type")?;
    let out = match kind.as_deref() {
        // Legacy `function_call: {name}`.
        None => ToolChoice::Named(tools::by_name(choice.required("name")?)),
        Some(kind @ ("function" | "custom")) => {
            ToolChoice::Named(chosen(kind, &mut choice, report)?)
        }
        Some("allowed_tools") => {
            let at = at.key("allowed_tools");
            let mut allowed = Fields::new(choice.required("allowed_tools")?, &at)?;
            let required = allowed.required::<String>("mode")? == "required";
            let parent = at.key("tools");
            let tools = allowed
                .array("tools")?
                .into_iter()
                .enumerate()
                .map(|(index, tool)| {
                    let at = parent.index(index);
                    let mut tool = Fields::new(tool, &at)?;
                    let kind: String = tool.required("type")?;
                    let out = chosen(&kind, &mut tool, report)?;
                    tool.finish(report);
                    Ok(out)
                })
                .collect::<Result<_>>()?;
            allowed.finish(report);
            ToolChoice::Allowed { required, tools }
        }
        Some(_) => return Err(at.key("type").error("unknown tool choice")),
    };
    choice.finish(report);
    Ok(out)
}

fn chosen(kind: &str, fields: &mut Fields<'_>, report: &mut Report) -> Result<ToolSelector> {
    let at = fields.at.key(kind);
    let mut tool = Fields::new(fields.required(kind)?, &at)?;
    let name = tool.required("name")?;
    tool.finish(report);
    Ok(ToolSelector {
        class: Some(match kind {
            "custom" => ToolClass::Custom,
            _ => ToolClass::Function,
        }),
        tool: tools::tool_name(name),
    })
}
