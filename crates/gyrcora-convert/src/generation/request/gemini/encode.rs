use super::{
    model::{Control, Model},
    parts::encode_parts,
    tools as declarations,
};
use crate::generation::{
    Report, error,
    request::{
        Result,
        controls::{
            CACHE_OFF, Thinking, budget_of, effort_of, ignore, is_set, is_true, lose, open_json,
            output_limit, reject_continuation, service_tier, unseal,
        },
        fields::{put, value},
        history::{Entry, History, Reply, arguments_object, output_parts},
        tools,
    },
};
use gyrcora_ir::generation::{
    Content, Context, Field, Format, Input, Modality, OutputConfig, Role, Sampling, ThinkingBudget,
    ThinkingMode, Thought, ToolOutput,
};
use gyrcora_protocol::Dialect;
use serde_json::{Map, Value, json};

const GEMINI: Dialect = Dialect::Gemini;

/// The largest budget every Gemini 2.5 model accepts.
const MAX_BUDGET: u64 = 24576;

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
        // Part of the URL.
        stream: _,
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
    if is_true(&background) {
        return Err(error("background", "target has no background requests"));
    }
    lose(
        is_set(&max_tool_calls),
        "max_tool_calls",
        "target has no tool call limit",
        report,
    );
    lose(
        matches!(parallel_tool_calls, Field::Value(false)),
        "parallel_tool_calls",
        "target may answer with several calls at once",
        report,
    );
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
    let mut history = History::new(GEMINI, instructions, items, report)?;
    let thinking = Thinking::new(history.reasoning.take().map_or(reasoning, Field::Value));
    let mut body = Map::new();
    let system = encode_parts(std::mem::take(&mut history.system), report)?;
    if !system.is_empty() {
        body.insert("systemInstruction".into(), json!({ "parts": system }));
    }
    let model = Model::new(model.as_deref());
    let contents = encode_contents(std::mem::take(&mut history.entries), report)?;
    lose(
        model.signed_calls && contents.iter().any(unsigned_calls),
        "items.signature",
        "earlier calls have no Gemini signature, which this model may require",
        report,
    );
    body.insert("contents".into(), contents.into());

    let encoded = declarations::encode(value(tools).unwrap_or_default(), report)?;
    let choice = tools::choice(tool_choice, GEMINI, &encoded.declared, report);
    let mut calling = declarations::encode_choice(choice, encoded.strict, report);
    // Gemini 3 refuses hosted tools next to functions without this flag.
    let mixed = !encoded.declared.is_empty() && encoded.list.len() > 1;
    if mixed && model.signed_calls {
        calling.get_or_insert_with(|| json!({}))["includeServerSideToolInvocations"] = true.into();
    }
    if !encoded.list.is_empty() {
        body.insert("tools".into(), encoded.list.into());
    }
    put(&mut body, "toolConfig", calling);

    let mut config = Map::new();
    encode_sampling(sampling, limit, &model, &mut config, report);
    if let Some(thinking) = encode_thinking(thinking, limit, &model, report) {
        config.insert("thinkingConfig".into(), thinking);
    }
    encode_output(output, &mut config, report)?;
    if !config.is_empty() {
        body.insert("generationConfig".into(), config.into());
    }
    if !safety.is_empty() {
        let safety: Vec<_> = safety
            .into_iter()
            .map(|setting| json!({ "category": setting.category, "threshold": setting.threshold }))
            .collect();
        body.insert("safetySettings".into(), safety.into());
    }
    encode_context(context, &mut body, report);
    put(&mut body, "store", value(store));
    put(&mut body, "serviceTier", service_tier(tier, GEMINI, report));
    Ok(Value::Object(body))
}

fn encode_sampling(
    sampling: Sampling,
    limit: Option<u64>,
    model: &Model,
    config: &mut Map<String, Value>,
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
    if model.candidates {
        put(config, "candidateCount", value(candidates));
    }
    put(config, "maxOutputTokens", limit);
    if model.sampling {
        put(config, "temperature", value(temperature));
        put(config, "topP", value(top_p));
        put(config, "topK", value(top_k));
    } else {
        for (present, field) in [
            (is_set(&temperature), "sampling.temperature"),
            (is_set(&top_p), "sampling.top_p"),
            (is_set(&top_k), "sampling.top_k"),
        ] {
            lose(
                present,
                field,
                "target model has no such sampling control",
                report,
            );
        }
    }
    put(config, "seed", value(seed));
    put(
        config,
        "stopSequences",
        value(stop).filter(|stop| !stop.is_empty()),
    );
    put(config, "frequencyPenalty", value(frequency_penalty));
    put(config, "presencePenalty", value(presence_penalty));
    put(config, "responseLogprobs", value(logprobs));
    put(config, "logprobs", value(top_logprobs));
    lose(
        is_set(&logit_bias),
        "sampling.logit_bias",
        "target has no token bias",
        report,
    );
}

/// Sends either a budget or a level. How models treat both together is undocumented.
fn encode_thinking(
    thinking: Thinking,
    limit: Option<u64>,
    model: &Model,
    report: &mut Report,
) -> Option<Value> {
    let Thinking {
        mode,
        budget,
        effort,
        summary: _,
        show,
        encrypted: _,
    } = thinking;
    let level_only = model.control == Control::Level;

    let mut out = Map::new();
    put(&mut out, "includeThoughts", show);
    let off = match mode {
        Some(ThinkingMode::Disabled) => true,
        Some(ThinkingMode::BetweenTools) => {
            report.loss(
                "reasoning.mode",
                "thinking only between tools is not available; thinking is off",
            );
            true
        }
        Some(ThinkingMode::Enabled | ThinkingMode::Adaptive) | None => false,
    };
    if off {
        if level_only {
            report.loss(
                "reasoning.mode",
                "target model thinks at least at the low level",
            );
            out.insert("thinkingLevel".into(), "LOW".into());
        } else {
            out.insert("thinkingBudget".into(), 0.into());
        }
        return Some(out.into());
    }

    let mut level = |effort: &str, report: &mut Report| {
        let level = match effort {
            "minimal" if !model.minimal => "LOW",
            "minimal" => "MINIMAL",
            "low" => "LOW",
            "medium" => "MEDIUM",
            "high" => "HIGH",
            "xhigh" | "max" => "XHIGH",
            _ => {
                report.loss("reasoning.effort", "target has no matching level");
                return;
            }
        };
        lose(
            effort == "max" || (effort == "minimal" && !model.minimal),
            "reasoning.effort",
            "nearest level the target model accepts",
            report,
        );
        out.insert("thinkingLevel".into(), level.into());
    };
    match (budget, effort) {
        (Some(ThinkingBudget::Tokens(tokens)), effort) if !level_only => {
            lose(
                effort.is_some(),
                "reasoning.effort",
                "the exact token budget takes precedence",
                report,
            );
            out.insert("thinkingBudget".into(), tokens.into());
        }
        (Some(ThinkingBudget::Tokens(tokens)), None) => {
            report.loss(
                "reasoning.budget",
                "token budget approximated by a thinking level",
            );
            level(effort_of(tokens, limit), report);
        }
        (budget, Some(effort)) if model.control != Control::Budget => {
            lose(
                budget.is_some_and(|budget| matches!(budget, ThinkingBudget::Tokens(_))),
                "reasoning.budget",
                "target model takes only a thinking level",
                report,
            );
            level(&effort, report);
        }
        (_, Some(effort)) => match budget_of(&effort, limit) {
            Some(tokens) => {
                report.loss("reasoning.effort", "effort approximated by a token budget");
                out.insert("thinkingBudget".into(), tokens.min(MAX_BUDGET).into());
            }
            None => report.loss("reasoning.effort", "target has no matching budget"),
        },
        // -1 lets the model decide.
        (Some(ThinkingBudget::Dynamic), None) if !level_only => {
            out.insert("thinkingBudget".into(), (-1).into());
        }
        (None, None) if mode.is_some() && !level_only => {
            out.insert("thinkingBudget".into(), (-1).into());
        }
        _ => {}
    }
    (!out.is_empty()).then(|| out.into())
}

fn encode_output(
    output: OutputConfig,
    config: &mut Map<String, Value>,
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
    if let Some(modalities) = value(modalities) {
        let modalities: Vec<_> = modalities
            .into_iter()
            .map(|modality| match modality {
                Modality::Text => "TEXT",
                Modality::Image => "IMAGE",
                Modality::Audio => "AUDIO",
                Modality::Video => "VIDEO",
                Modality::Document => "DOCUMENT",
            })
            .collect();
        config.insert("responseModalities".into(), modalities.into());
    }
    match value(format) {
        None => {}
        Some(Format::Text) => {
            config.insert("responseMimeType".into(), "text/plain".into());
        }
        Some(Format::JsonObject) => {
            config.insert("responseMimeType".into(), "application/json".into());
        }
        // The name and description only label the schema.
        Some(Format::JsonSchema {
            name: _,
            description: _,
            schema,
            strict,
        }) => {
            lose(
                !is_true(&strict),
                "output.format.strict",
                "target always enforces the schema",
                report,
            );
            let mime = value(mime_type).unwrap_or_else(|| "application/json".into());
            config.insert("responseMimeType".into(), mime.into());
            config.insert(
                "responseJsonSchema".into(),
                open_json(&schema, "output.format.schema")?,
            );
        }
    }
    // Voices and audio encodings are named by each provider.
    lose(
        is_set(&audio),
        "output.audio",
        "target uses its own default voice and encoding",
        report,
    );
    if let Some(image) = value(image) {
        let mut out = Map::new();
        put(&mut out, "imageSize", image.size);
        put(&mut out, "aspectRatio", image.aspect_ratio);
        put(&mut out, "background", image.background);
        config.insert("imageConfig".into(), out.into());
    }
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
    Ok(())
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
    put(body, "cachedContent", value(cached_content));
    match value(cache_control) {
        Some(cache) if cache.kind == CACHE_OFF => {
            body.insert("cacheControl".into(), json!({ "mode": "OFF" }));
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
}

fn encode_contents(entries: Vec<Entry>, report: &mut Report) -> Result<Vec<Value>> {
    let mut contents: Vec<(&str, Vec<Value>)> = Vec::new();
    let mut extend = |role: &'static str, parts: Vec<Value>| {
        if parts.is_empty() {
            return;
        }
        match contents.last_mut() {
            Some((last, list)) if *last == role => list.extend(parts),
            _ => contents.push((role, parts)),
        }
    };
    for entry in entries {
        match entry {
            Entry::Message(message) => {
                ignore(
                    message.phase.is_some(),
                    "items.phase",
                    "target does not label message phases",
                    report,
                );
                lose(
                    message.name.is_some(),
                    "items.name",
                    "target messages have no participant name",
                    report,
                );
                ignore(
                    message
                        .content
                        .iter()
                        .any(|part| part.cache_control.is_some()),
                    "items.cache_control",
                    "target caches prefixes on its own",
                    report,
                );
                let role = match message.role {
                    Role::Assistant => "model",
                    Role::System | Role::Developer => {
                        report.loss(
                            "items.role",
                            "instructions within the conversation sent as user text",
                        );
                        "user"
                    }
                    Role::User | Role::Tool | Role::Function => "user",
                };
                extend(role, encode_parts(message.content, report)?);
            }
            Entry::Thought(_, thought) => {
                extend(
                    "model",
                    encode_thought(thought, report).into_iter().collect(),
                );
            }
            Entry::Call(call) if call.server => {
                report.loss(
                    "items.server_tool",
                    "earlier hosted tool use cannot be replayed",
                );
            }
            Entry::Call(call) => {
                let args = arguments_object(&call.id, call.input)?;
                let mut part = json!({
                    "functionCall": { "id": call.id, "name": call.name, "args": args }
                });
                if call.id.starts_with("call_gw_") {
                    part["functionCall"].as_object_mut().unwrap().remove("id");
                }
                let foreign = call.signature.is_some();
                match unseal(call.signature, GEMINI) {
                    Some(signature) => part["thoughtSignature"] = signature.into(),
                    None => lose(
                        foreign,
                        "items.signature",
                        "signature belongs to another protocol",
                        report,
                    ),
                }
                extend("model", vec![part]);
            }
            Entry::Result(reply) if reply.server => {}
            Entry::Result(reply) => extend("user", vec![encode_result(reply, report)?]),
            Entry::Compaction { .. } | Entry::CompactionTrigger => {
                return Err(error("items.compaction", "target has no compaction item"));
            }
        }
    }
    Ok(contents
        .into_iter()
        .map(|(role, parts)| json!({ "role": role, "parts": parts }))
        .collect())
}

fn encode_thought(thought: Thought, report: &mut Report) -> Option<Value> {
    let Some(signature) = unseal(thought.encrypted, GEMINI) else {
        report.loss(
            "items.reasoning",
            "reasoning without a credential of the target is not replayed",
        );
        return None;
    };
    Some(json!({
        "thought": true,
        "text": thought.text.concat(),
        "thoughtSignature": signature
    }))
}

/// Gemini reads a function's result from `output` and its failure from `error`.
fn encode_result(reply: Reply, report: &mut Report) -> Result<Value> {
    let failed = reply.is_error == Some(true) || matches!(reply.output, ToolOutput::Error { .. });
    let mut media = Vec::new();
    let payload = match reply.output {
        ToolOutput::Json(json) => open_json(&json, "items.tool_result")?,
        output => {
            let mut texts = Vec::new();
            for part in output_parts(output, GEMINI, report)? {
                match part.body {
                    Content::Text(text) => texts.push(Value::String(text)),
                    _ => media.extend(encode_parts(vec![part], report)?),
                }
            }
            match texts.len() {
                0 => "".into(),
                1 => texts.remove(0),
                _ => texts.into(),
            }
        }
    };
    let response = match payload {
        // An object without the two reserved keys is the documented free form.
        payload @ Value::Object(_) if !failed => payload,
        payload if failed => json!({ "error": payload }),
        payload => json!({ "output": payload }),
    };
    let mut out = json!({ "id": reply.id, "name": reply.name, "response": response });
    if reply.id.starts_with("call_gw_") {
        out.as_object_mut().unwrap().remove("id");
    }
    if !media.is_empty() {
        out["parts"] = media.into();
    }
    let mut part = json!({ "functionResponse": out });
    let foreign = reply.signature.is_some();
    match unseal(reply.signature, GEMINI) {
        Some(signature) => part["thoughtSignature"] = signature.into(),
        None => lose(
            foreign,
            "items.signature",
            "signature belongs to another protocol",
            report,
        ),
    }
    Ok(part)
}

/// Gemini 3 signs the first call of a turn and checks for it later.
fn unsigned_calls(content: &Value) -> bool {
    content["parts"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|part| part.get("functionCall").is_some())
        .is_some_and(|part| part.get("thoughtSignature").is_none())
}
