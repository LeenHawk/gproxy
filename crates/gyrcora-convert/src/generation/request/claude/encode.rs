use super::{
    blocks::encode_parts,
    thinking::{self, Model},
    tools as declarations,
};
use crate::generation::{
    Report, error,
    request::{
        Result,
        controls::{
            self, CACHE_EXPLICIT, CACHE_OFF, Thinking, claude_cache, ignore, is_set, is_true, lose,
            output_limit, reject_continuation, service_tier, unseal,
        },
        fields::{put, value},
        history::{Entry, History, arguments_object, output_parts, take_mark},
        hosted, mcp, tools,
    },
};
use gyrcora_ir::generation::{
    CacheControl, Context, Field, Format, Input, OutputConfig, Role, Sampling, Thought,
};
use gyrcora_protocol::Dialect;
use serde_json::{Map, Value, json};

const CLAUDE: Dialect = Dialect::Claude;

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
    if is_true(&background) {
        return Err(error("background", "target has no background requests"));
    }
    for (present, field) in [
        (is_set(&max_tool_calls), "max_tool_calls"),
        (!safety.is_empty(), "safety"),
        (is_true(&store), "store"),
    ] {
        lose(present, field, "target has no such control", report);
    }
    ignore(
        is_set(&metadata),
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

    let limit = output_limit(&sampling, report).ok_or_else(|| {
        error(
            "max_tokens",
            "target requires an output limit and the model's limit is unknown",
        )
    })?;
    let mut history = History::new(CLAUDE, instructions, items, report)?;
    let thinking = Thinking::new(history.reasoning.take().map_or(reasoning, Field::Value));
    let family = Model::new(model.as_deref());
    let limit = family.output_limit(limit, report);

    let mut body = Map::new();
    put(&mut body, "model", model);
    body.insert("max_tokens".into(), limit.into());
    let system = encode_parts(std::mem::take(&mut history.system), report)?;
    if !system.is_empty() {
        body.insert("system".into(), system.into());
    }
    let (mut list, declared) = declarations::encode(value(tools).unwrap_or_default(), report)?;
    let choice = tools::choice(tool_choice, CLAUDE, &declared, report);
    let choice = declarations::encode_choice(choice, value(parallel_tool_calls), &mut list, report);
    let servers = mcp::servers(&mut list);
    if !servers.is_empty() {
        body.insert("mcp_servers".into(), servers.into());
    }
    put(&mut body, "tool_choice", choice);
    let entries = std::mem::take(&mut history.entries);
    let messages = encode_messages(entries, &family, &list, report)?;
    if !list.is_empty() {
        body.insert("tools".into(), list.into());
    }

    let mut config = Map::new();
    let effort = thinking::encode(thinking, limit, &family, &mut body, report);
    put(&mut config, "effort", effort);
    encode_output(output, &mut config, report)?;
    if !config.is_empty() {
        body.insert("output_config".into(), config.into());
    }
    thinking::reconcile(&family, &messages, &mut body, report);
    body.insert("messages".into(), messages.into());

    encode_sampling(sampling, &mut body, report);
    encode_context(context, &mut body, report);
    put(&mut body, "stream", value(stream));
    put(
        &mut body,
        "service_tier",
        service_tier(tier, CLAUDE, report),
    );
    if let Some(user) = value(user).or(value(safety_identifier)) {
        body.insert("metadata".into(), json!({ "user_id": user }));
    }
    Ok(Value::Object(body))
}

fn encode_sampling(sampling: Sampling, body: &mut Map<String, Value>, report: &mut Report) {
    let Sampling {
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
    if let Some(stop) = value(stop).filter(|stop| !stop.is_empty()) {
        body.insert("stop_sequences".into(), stop.into());
    }
    // The current Messages API has removed its sampling parameters.
    for (present, field) in [
        (is_set(&temperature), "sampling.temperature"),
        (is_set(&top_p), "sampling.top_p"),
        (is_set(&top_k), "sampling.top_k"),
        (is_set(&seed), "sampling.seed"),
        (is_set(&frequency_penalty), "sampling.frequency_penalty"),
        (is_set(&presence_penalty), "sampling.presence_penalty"),
        (is_set(&logit_bias), "sampling.logit_bias"),
        (is_true(&logprobs), "sampling.logprobs"),
        (is_set(&top_logprobs), "sampling.top_logprobs"),
    ] {
        lose(
            present,
            field,
            "target has no such sampling control",
            report,
        );
    }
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
    controls::text_output(modalities, report)?;
    match value(format) {
        None | Some(Format::Text) => {}
        Some(Format::JsonObject) => {
            report.loss(
                "output.format",
                "target has no JSON mode without a schema; only the prompt asks for JSON",
            );
        }
        // The name and description only label the schema.
        Some(Format::JsonSchema {
            name: _,
            description: _,
            schema,
            strict,
        }) => {
            lose(
                !controls::is_true(&strict),
                "output.format.strict",
                "target always enforces the schema",
                report,
            );
            let schema = controls::open_json(&schema, "output.format.schema")?;
            config.insert(
                "format".into(),
                json!({ "type": "json_schema", "schema": schema }),
            );
        }
    }
    for (present, field) in [
        (is_set(&mime_type), "output.mime_type"),
        (is_set(&verbosity), "output.verbosity"),
        (is_set(&audio), "output.audio"),
        (is_set(&image), "output.image"),
        (is_set(&prediction), "output.prediction"),
    ] {
        lose(present, field, "target has no such output control", report);
    }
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
    ignore(
        is_set(&cache_retention),
        "context.cache_retention",
        "only affects cost",
        report,
    );
    let cache = match (value(cache_control), value(cache_key)) {
        (Some(cache), _) if matches!(cache.kind.as_str(), CACHE_OFF | CACHE_EXPLICIT) => None,
        (Some(cache), _) => Some(cache),
        // A cache key asks to reuse the shared prefix. Claude only does that for a
        // marked prefix, and this mark moves along with the conversation.
        (None, Some(key)) if !key.is_empty() => {
            report.ignored(
                "context.cache_key",
                "mapped to automatic prefix caching without the key",
            );
            Some(CacheControl {
                kind: controls::CACHE_EPHEMERAL.into(),
                ttl: None,
            })
        }
        _ => None,
    };
    put(body, "cache_control", cache.as_ref().map(claude_cache));
}

/// Messages of alternating roles. Neighboring turns of one role merge.
#[derive(Default)]
struct Messages {
    list: Vec<(&'static str, Vec<Value>)>,
}

impl Messages {
    fn turn(&mut self, role: &'static str) -> &mut Vec<Value> {
        if self.list.last().is_none_or(|(last, _)| *last != role) {
            self.list.push((role, Vec::new()));
        }
        let last = self.list.len() - 1;
        &mut self.list[last].1
    }

    fn extend(&mut self, role: &'static str, blocks: Vec<Value>) {
        if !blocks.is_empty() {
            self.turn(role).extend(blocks);
        }
    }

    /// Results come first in their message.
    fn result(&mut self, block: Value, report: &mut Report) {
        let blocks = self.turn("user");
        let position = blocks
            .iter()
            .position(|block| !is(block, "tool_result"))
            .unwrap_or(blocks.len());
        lose(
            position < blocks.len(),
            "items.order",
            "tool results placed before the other content of the turn",
            report,
        );
        blocks.insert(position, block);
    }

    /// Calls end their turn, so later text goes before them.
    fn text(&mut self, new: Vec<Value>, report: &mut Report) {
        if new.is_empty() {
            return;
        }
        let blocks = self.turn("assistant");
        let calls = blocks
            .iter()
            .rev()
            .take_while(|block| is(block, "tool_use"))
            .count();
        lose(
            calls > 0,
            "items.order",
            "text after a tool call is placed before it",
            report,
        );
        let position = blocks.len() - calls;
        blocks.splice(position..position, new);
    }
}

fn is(block: &Value, kind: &str) -> bool {
    block["type"] == kind
}

fn encode_messages(
    mut entries: Vec<Entry>,
    model: &Model,
    tools: &[Value],
    report: &mut Report,
) -> Result<Vec<Value>> {
    let mut messages = Messages::default();
    let mut results = hosted::results(&mut entries);
    let answers = before_answer(&entries, model);
    for (index, entry) in entries.into_iter().enumerate() {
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
                match message.role {
                    Role::Assistant => {
                        let mut parts = message.content;
                        let count = parts.len();
                        parts.retain(|part| {
                            !matches!(part.body, gyrcora_ir::generation::Content::Media(_))
                        });
                        lose(
                            parts.len() < count,
                            "items.media",
                            "assistant messages carry no media",
                            report,
                        );
                        let blocks = encode_parts(parts, report)?;
                        messages.text(blocks, report);
                    }
                    Role::System | Role::Developer => {
                        let after = messages.list.last().map(|(role, _)| *role);
                        let kept = matches!(after, Some("user" | "system"))
                            && answers.get(index) == Some(&true);
                        lose(
                            !kept,
                            "items.role",
                            "instructions within the conversation sent as user text",
                            report,
                        );
                        let role = if kept { "system" } else { "user" };
                        messages.extend(role, encode_parts(message.content, report)?);
                    }
                    Role::User | Role::Tool | Role::Function => {
                        messages.extend("user", encode_parts(message.content, report)?);
                    }
                }
            }
            Entry::Thought(_, thought) => {
                messages.extend("assistant", encode_thought(thought, report))
            }
            Entry::Call(call) if call.server => {
                let reply = results.remove(&call.id);
                let blocks = hosted::to_claude(call, reply, tools, report)?;
                messages.text(blocks, report);
            }
            Entry::Call(call) => {
                lose(
                    call.signature.is_some(),
                    "items.signature",
                    "signature belongs to another protocol",
                    report,
                );
                let input = arguments_object(&call.id, call.input)?;
                messages.turn("assistant").push(json!({
                    "type": "tool_use",
                    "id": call.id,
                    "name": call.name,
                    "input": input
                }));
            }
            Entry::Result(reply) => {
                let mut parts = output_parts(reply.output, CLAUDE, report)?;
                // Nested content cannot be cached, only the whole result.
                let cache = take_mark(&mut parts);
                let mut out = Map::new();
                out.insert("type".into(), "tool_result".into());
                out.insert("tool_use_id".into(), reply.id.into());
                let blocks = encode_parts(parts, report)?;
                if !blocks.is_empty() {
                    out.insert("content".into(), blocks.into());
                }
                put(&mut out, "is_error", reply.is_error);
                put(&mut out, "cache_control", cache.as_ref().map(claude_cache));
                messages.result(out.into(), report);
            }
            Entry::Compaction { summary, encrypted } => {
                messages.turn("assistant").push(json!({
                    "type": "compaction",
                    "content": summary,
                    "encrypted_content": encrypted
                }));
            }
            Entry::CompactionTrigger => {
                return Err(error("items", "target cannot compact on demand"));
            }
        }
    }
    Ok(messages
        .list
        .into_iter()
        .map(|(role, content)| json!({ "role": role, "content": content }))
        .collect())
}

/// Marks instructions that are followed by an assistant turn or the end of the request.
/// Claude accepts the system role only there. Empty when the model never does.
fn before_answer(entries: &[Entry], model: &Model) -> Vec<bool> {
    if !model.mid_system() {
        return Vec::new();
    }
    let mut answered = true;
    let mut out = vec![false; entries.len()];
    for (index, entry) in entries.iter().enumerate().rev() {
        let role = match entry {
            Entry::Message(message) => &message.role,
            Entry::Thought(..) | Entry::Call(_) => &Role::Assistant,
            _ => &Role::User,
        };
        match role {
            Role::System | Role::Developer => out[index] = answered,
            role => answered = matches!(role, Role::Assistant),
        }
    }
    out
}

/// The signature covers the text, so both are replayed together or not at all.
fn encode_thought(thought: Thought, report: &mut Report) -> Vec<Value> {
    let Thought {
        text,
        summary: _,
        encrypted,
        redacted,
    } = thought;
    let mut out = Vec::new();
    if let Some(data) = unseal(redacted, CLAUDE) {
        out.push(json!({ "type": "redacted_thinking", "data": data }));
    }
    if let Some(signature) = unseal(encrypted, CLAUDE) {
        out.push(json!({
            "type": "thinking",
            "thinking": text.concat(),
            "signature": signature
        }));
    }
    lose(
        out.is_empty(),
        "items.reasoning",
        "reasoning without a credential of the target is not replayed",
        report,
    );
    out
}
