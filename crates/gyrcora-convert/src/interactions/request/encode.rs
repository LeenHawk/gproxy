use crate::{
    Applied as Report,
    generation::{
        error,
        request::{
            controls::{
                CACHE_OFF, Thinking, effort_of, ignore, is_set, is_true, lose, open_json,
                output_limit, reject_continuation, service_tier, unseal,
            },
            fields::{put, value},
            gemini::model::Model,
            history::{Entry, History, Reply, arguments_object},
            tools::choice,
        },
    },
    interactions::{Result, content, steps, tools},
};
use gyrcora_ir::generation::{
    Content, Context, Continuation, Field, Format, Input, Message, Modality, OutputConfig, Part,
    Role, SafetySetting, Sampling, Sealed, ThinkingBudget, ThinkingMode, ToolOutput,
};
use gyrcora_protocol::Dialect;
use serde_json::{Map, Value, json};

const GEMINI: Dialect = Dialect::Gemini;

/// The categories this operation can filter.
const CATEGORIES: [&str; 5] = [
    "hate_speech",
    "dangerous_content",
    "harassment",
    "sexually_explicit",
    "jailbreak",
];

pub(crate) fn encode(input: Input, report: &mut Report) -> Result<Value> {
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
        tools: declared,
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
    match continuation {
        Field::Value(Continuation::ContinuationToken(token)) => {
            body.insert("continuation_token".into(), token.into());
        }
        other => reject_continuation(other)?,
    }
    if matches!(&multi_agent, Field::Value(agents) if agents.enabled) {
        return Err(error("multi_agent", "target has no hosted sub-agents"));
    }
    if is_true(&background) {
        return Err(error(
            "background",
            "the client cannot poll a background interaction",
        ));
    }
    for (present, field, reason) in [
        (
            is_set(&max_tool_calls),
            "max_tool_calls",
            "target has no tool call limit",
        ),
        (
            matches!(parallel_tool_calls, Field::Value(false)),
            "parallel_tool_calls",
            "target may answer with several calls at once",
        ),
    ] {
        lose(present, field, reason, report);
    }
    ignore(
        is_set(&user) || is_set(&safety_identifier) || is_set(&metadata),
        "metadata",
        "does not affect the generated content",
        report,
    );
    ignore(
        is_set(&stream_options),
        "stream_options",
        "usage is always streamed",
        report,
    );

    let limit = output_limit(&sampling, report);
    let native = Model::new(model.as_deref());
    let updates = updates_instructions(model.as_deref());
    if let Some(model) = &model {
        let model = model.strip_prefix("models/").unwrap_or(model);
        body.insert("model".into(), model.into());
    }
    let mut history = History::new(GEMINI, instructions, items, report)?;
    let thinking = Thinking::new(history.reasoning.take().map_or(reasoning, Field::Value));
    let system = join(std::mem::take(&mut history.system), report);
    put(&mut body, "system_instruction", system);
    let steps = encode_steps(std::mem::take(&mut history.entries), updates, report)?;
    body.insert("input".into(), steps.into());

    let encoded = tools::encode(value(declared).unwrap_or_default(), report)?;
    let choice = choice(tool_choice, GEMINI, &encoded.declared, report);
    let mut config = Map::new();
    put(
        &mut config,
        "tool_choice",
        tools::encode_choice(choice, encoded.strict, report),
    );
    if !encoded.list.is_empty() {
        body.insert("tools".into(), encoded.list.into());
    }
    encode_sampling(sampling, limit, &native, &mut config, report);
    encode_thinking(thinking, limit, &native, &mut config, report);
    if !config.is_empty() {
        body.insert("generation_config".into(), config.into());
    }
    put(
        &mut body,
        "response_format",
        encode_formats(output, report)?,
    );
    encode_safety(safety, &mut body, report);
    encode_context(context, &mut body, report)?;
    put(&mut body, "store", value(store));
    put(&mut body, "stream", value(stream));
    put(
        &mut body,
        "service_tier",
        service_tier(tier, GEMINI, report),
    );
    Ok(body.into())
}

/// Models that accept `system_input` steps, as listed when the step was announced.
fn updates_instructions(model: Option<&str>) -> bool {
    let name = model.and_then(|name| name.rsplit('/').next());
    name.is_some_and(|name| {
        ["gemini-4-carbon", "gemini-4-neon", "gemini-4-hydrogen"]
            .iter()
            .any(|family| name.starts_with(family))
    })
}

fn join(parts: Vec<Part>, report: &mut Report) -> Option<String> {
    let mut texts = Vec::with_capacity(parts.len());
    for part in parts {
        match part.body {
            Content::Text(text) => texts.push(text),
            _ => report.loss("system_instruction", "instructions can only be text"),
        }
    }
    (!texts.is_empty()).then(|| texts.join("\n\n"))
}

fn encode_steps(entries: Vec<Entry>, updates: bool, report: &mut Report) -> Result<Vec<Value>> {
    let mut out = Vec::new();
    for entry in entries {
        match entry {
            Entry::Message(message) => encode_message(message, updates, &mut out, report)?,
            Entry::Thought(_, thought) => match unseal(thought.encrypted, GEMINI) {
                Some(signature) => {
                    let texts = thought.text.into_iter().chain(thought.summary);
                    out.push(steps::sign(steps::thought(texts), Some(signature)));
                }
                None => report.loss(
                    "input.thought",
                    "reasoning without a credential of the target is not replayed",
                ),
            },
            Entry::Call(call) if call.server => {
                report.loss("input.hosted", "earlier hosted tool use cannot be replayed")
            }
            Entry::Result(reply) if reply.server => {}
            Entry::Call(call) => {
                let arguments = arguments_object(&call.id, call.input)?;
                let step = json!({
                    "type": "function_call", "id": call.id, "name": call.name,
                    "arguments": arguments,
                });
                out.push(steps::sign(step, own(call.signature, report)));
            }
            Entry::Result(reply) => out.push(encode_result(reply, report)?),
            Entry::Compaction { .. } | Entry::CompactionTrigger => {
                return Err(error("input.compaction", "target has no compaction item"));
            }
        }
    }
    Ok(out)
}

fn own(signature: Option<Sealed>, report: &mut Report) -> Option<String> {
    let present = signature.is_some();
    let own = unseal(signature, GEMINI);
    lose(
        present && own.is_none(),
        "input.signature",
        "signature belongs to another protocol",
        report,
    );
    own
}

fn encode_message(
    message: Message,
    updates: bool,
    out: &mut Vec<Value>,
    report: &mut Report,
) -> Result<()> {
    ignore(
        message.phase.is_some(),
        "input.phase",
        "target does not label message phases",
        report,
    );
    lose(
        message.name.is_some(),
        "input.name",
        "target messages have no participant name",
        report,
    );
    ignore(
        message
            .content
            .iter()
            .any(|part| part.cache_control.is_some()),
        "input.cache_control",
        "target caches prefixes on its own",
        report,
    );
    let kind = match message.role {
        Role::Assistant => "model_output",
        Role::System | Role::Developer if updates => "system_input",
        Role::System | Role::Developer => {
            report.loss(
                "input.role",
                "instructions within the conversation sent as user text",
            );
            "user_input"
        }
        Role::User | Role::Tool | Role::Function => "user_input",
    };
    let mut content = Vec::new();
    let flush = |content: &mut Vec<Value>, out: &mut Vec<Value>| {
        if !content.is_empty() {
            out.push(json!({ "type": kind, "content": std::mem::take(content) }));
        }
    };
    // Code runs are steps of their own, paired by an ID the source did not have.
    let mut running = None;
    for mut part in message.content {
        let signature = own(part.signature.take(), report);
        match part.body {
            Content::ExecutableCode { language, code } => {
                flush(&mut content, out);
                let id = format!("code_{}", out.len());
                match steps::code(&id, language, code) {
                    Some(step) => {
                        out.push(steps::sign(step, signature));
                        running = Some(id);
                    }
                    None => {
                        report.loss("input.code", "target replays only Python and Bash code");
                        running = None;
                    }
                }
            }
            Content::CodeResult { outcome, output } => {
                flush(&mut content, out);
                match running.take() {
                    Some(id) => {
                        let step = steps::code_result(&id, &outcome, output);
                        out.push(steps::sign(step, signature));
                    }
                    None => report.loss("input.code", "a result apart from its code"),
                }
            }
            _ => {
                // Text has no signature of its own, but a thought may be nothing else.
                if signature.is_some() {
                    flush(&mut content, out);
                    out.push(steps::sign(steps::thought([]), signature));
                }
                if matches!(&part.body, Content::Text(text) if text.is_empty()) {
                    continue;
                }
                let block = content::encode(part, report)?;
                content.push(block.ok_or_else(|| {
                    error("input.content", "target has no block for this content")
                })?);
            }
        }
    }
    flush(&mut content, out);
    Ok(())
}

fn encode_result(reply: Reply, report: &mut Report) -> Result<Value> {
    let failed = reply.is_error == Some(true) || matches!(reply.output, ToolOutput::Error { .. });
    let mut step = json!({
        "type": "function_result", "call_id": reply.id, "name": reply.name,
        "result": content::encode_result(reply.output, report)?,
    });
    if failed {
        step["is_error"] = true.into();
    }
    Ok(steps::sign(step, own(reply.signature, report)))
}

fn encode_sampling(
    sampling: Sampling,
    limit: Option<u64>,
    model: &Model,
    config: &mut Map<String, Value>,
    report: &mut Report,
) {
    let Sampling {
        // More than one candidate has already become several calls.
        candidates: _,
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
    put(config, "max_output_tokens", limit);
    if model.sampling {
        put(config, "temperature", value(temperature));
        put(config, "top_p", value(top_p));
    } else {
        lose(
            is_set(&temperature) || is_set(&top_p),
            "sampling.temperature",
            "target model has no such sampling control",
            report,
        );
    }
    put(config, "seed", value(seed));
    put(
        config,
        "stop_sequences",
        value(stop).filter(|stop| !stop.is_empty()),
    );
    for (present, field) in [
        (is_set(&top_k), "sampling.top_k"),
        (is_set(&frequency_penalty), "sampling.frequency_penalty"),
        (is_set(&presence_penalty), "sampling.presence_penalty"),
        (is_set(&logit_bias), "sampling.logit_bias"),
        (is_true(&logprobs), "sampling.logprobs"),
        (is_set(&top_logprobs), "sampling.top_logprobs"),
    ] {
        lose(present, field, "target has no such control", report);
    }
}

fn encode_thinking(
    thinking: Thinking,
    limit: Option<u64>,
    model: &Model,
    config: &mut Map<String, Value>,
    report: &mut Report,
) {
    let Thinking {
        mode,
        budget,
        effort,
        summary: _,
        show,
        encrypted: _,
    } = thinking;
    let shown = show.map(|show| if show { "auto" } else { "none" });
    put(config, "thinking_summaries", shown);
    let lowest = if model.minimal { "minimal" } else { "low" };
    let tokens = match budget {
        Some(ThinkingBudget::Tokens(tokens)) => Some(tokens),
        Some(ThinkingBudget::Dynamic) | None => None,
    };
    let level = match (mode, effort, tokens) {
        (Some(ThinkingMode::Disabled | ThinkingMode::BetweenTools), _, _) => {
            report.loss(
                "reasoning.mode",
                "thinking cannot be turned off, the lowest level is used",
            );
            lowest
        }
        (_, Some(effort), tokens) => {
            lose(
                tokens.is_some(),
                "reasoning.budget",
                "target takes only a thinking level",
                report,
            );
            let level = match effort.as_str() {
                "minimal" => lowest,
                "low" => "low",
                "medium" => "medium",
                "high" => "high",
                "xhigh" | "max" => "xhigh",
                _ => return report.loss("reasoning.effort", "target has no matching level"),
            };
            lose(
                level != effort,
                "reasoning.effort",
                "nearest level the target model accepts",
                report,
            );
            level
        }
        (_, None, Some(tokens)) => {
            report.loss(
                "reasoning.budget",
                "token budget approximated by a thinking level",
            );
            effort_of(tokens, limit)
        }
        (_, None, None) => return,
    };
    config.insert("thinking_level".into(), level.into());
}

fn encode_formats(output: OutputConfig, report: &mut Report) -> Result<Option<Value>> {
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
    let text = match value(format) {
        None => None,
        Some(Format::Text) => Some(json!({ "type": "text", "mime_type": "text/plain" })),
        Some(Format::JsonObject) => {
            Some(json!({ "type": "text", "mime_type": "application/json" }))
        }
        // The target always follows the schema and has no place for its label.
        Some(Format::JsonSchema { schema, strict, .. }) => {
            lose(
                !is_true(&strict),
                "output.format.strict",
                "target always enforces the schema",
                report,
            );
            lose(
                is_set(&mime_type),
                "output.mime_type",
                "a schema only applies to JSON",
                report,
            );
            Some(json!({
                "type": "text", "mime_type": "application/json",
                "schema": open_json(&schema, "output.format.schema")?,
            }))
        }
    };
    let modalities = value(modalities).unwrap_or_default();
    let mut formats = Vec::new();
    // Text alone needs no entry, but the other kinds replace it unless it is listed.
    let listed = modalities.len() > 1 && modalities.contains(&Modality::Text);
    formats.extend(text.or_else(|| listed.then(|| json!({ "type": "text" }))));
    let image = value(image);
    lose(
        image.is_some() && !modalities.contains(&Modality::Image),
        "output.image",
        "no image was asked for",
        report,
    );
    let mut image = image;
    for modality in modalities {
        formats.push(match modality {
            Modality::Text => continue,
            Modality::Image => {
                let mut native = Map::new();
                native.insert("type".into(), "image".into());
                if let Some(image) = image.take() {
                    put(&mut native, "image_size", image.size);
                    put(&mut native, "aspect_ratio", image.aspect_ratio);
                    put(&mut native, "background", image.background);
                    let mime = image.format.filter(|mime| mime.starts_with("image/"));
                    put(&mut native, "mime_type", mime);
                }
                native.into()
            }
            Modality::Audio => json!({ "type": "audio" }),
            Modality::Video => json!({ "type": "video" }),
            Modality::Document => {
                report.loss("output.modalities", "target cannot generate documents");
                continue;
            }
        });
    }
    // Voices and audio encodings are named by each provider.
    lose(
        is_set(&audio),
        "output.audio",
        "target uses its own default voice and encoding",
        report,
    );
    lose(
        is_set(&verbosity),
        "output.verbosity",
        "target has no verbosity control",
        report,
    );
    lose(
        is_set(&prediction),
        "output.prediction",
        "target has no predicted output",
        report,
    );
    ignore(
        is_set(&include),
        "output.include",
        "only selects extra response details",
        report,
    );
    Ok(match formats.len() {
        0 | 1 => formats.pop(),
        _ => Some(formats.into()),
    })
}

fn encode_safety(safety: Vec<SafetySetting>, body: &mut Map<String, Value>, report: &mut Report) {
    let mut settings = Vec::new();
    for setting in safety {
        let category = setting.category.to_ascii_lowercase();
        let category = category.strip_prefix("harm_category_").unwrap_or(&category);
        let threshold = setting.threshold.to_ascii_lowercase();
        let threshold = match threshold.as_str() {
            "block_none" => "off",
            "harm_block_threshold_unspecified" => continue,
            other => other,
        };
        if !CATEGORIES.contains(&category) {
            report.loss("safety_settings", "target does not filter this category");
            continue;
        }
        settings.push(json!({ "type": category, "threshold": threshold }));
    }
    if !settings.is_empty() {
        body.insert("safety_settings".into(), settings.into());
    }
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
    // The cache holds a part of the prompt.
    if is_set(&cached_content) {
        return Err(error(
            "cachedContent",
            "target cannot read an explicit cache",
        ));
    }
    match value(cache_control) {
        Some(cache) if cache.kind == CACHE_OFF => {
            body.insert("cache_control".into(), json!({ "mode": "off" }));
        }
        cache => ignore(
            cache.is_some() || is_set(&cache_key) || is_set(&cache_retention),
            "context.cache_control",
            "target caches prefixes on its own",
            report,
        ),
    }
    for (present, field) in [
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
    Ok(())
}
