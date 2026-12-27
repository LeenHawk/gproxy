use super::{blocks::decode_message, tools};
use crate::generation::{
    Report,
    request::{
        Result,
        controls::{decode_claude_cache, json_bytes, set_effort, text},
        fields::{Fields, Path, field},
        history::message,
        mcp,
    },
};
use gyrcora_ir::generation::{
    Context, ContextEdit, Continuation, Field, Format, Input, Item, ItemBody, OutputConfig,
    Reasoning, Role, Sampling, ThinkingBudget, ThinkingMode,
};
use serde_json::Value;

pub(in crate::generation::request) fn decode(body: Value, report: &mut Report) -> Result<Input> {
    let root = Path::Root;
    let mut body = Fields::new(body, &root)?;

    let instructions = match body.take("system") {
        None => Field::Absent,
        Some(Value::String(system)) => {
            Field::Value(vec![message(Role::System, vec![text(system)])])
        }
        Some(Value::Array(blocks)) => {
            let at = root.key("system");
            let parts = super::blocks::decode_parts(blocks, &at, report)?;
            Field::Value(vec![message(Role::System, parts)])
        }
        Some(_) => return Err(root.key("system").error("expected text or text blocks")),
    };

    let mut items: Vec<Item> = Vec::new();
    let messages = body.array("messages")?;
    let last_user = messages
        .iter()
        .rposition(|message| message.get("role").is_some_and(|role| role == "user"));
    let at = root.key("messages");
    for (index, value) in messages.into_iter().enumerate() {
        let answered = last_user.is_some_and(|last| last > index);
        decode_message(value, answered, &at.index(index), &mut items, report)?;
    }
    // Asks for a summary instead of an answer.
    if body.take("compaction").is_some() {
        items.push(Item {
            id: None,
            status: None,
            body: ItemBody::CompactionTrigger,
        });
    }

    let declared = body.array("tools")?;
    let mut declared = tools::decode(declared, &root.key("tools"), report)?;
    let added = items.iter_mut().filter_map(|item| match &mut item.body {
        ItemBody::AddTools(tools) => Some(tools),
        _ => None,
    });
    let servers = body.array("mcp_servers")?;
    mcp::connect(
        servers,
        &root.key("mcp_servers"),
        &mut declared,
        added,
        report,
    )?;
    let (tool_choice, parallel_tool_calls) = match body.take("tool_choice") {
        None => (Field::Absent, Field::Absent),
        Some(choice) => tools::decode_choice(choice, &root.key("tool_choice"), report)?,
    };

    let mut reasoning = decode_thinking(&mut body, report)?;
    let mut format = body.take("output_format");
    if let Some(config) = body.take("output_config") {
        let at = root.key("output_config");
        let mut config = Fields::new(config, &at)?;
        if let Some(effort) = config.take("effort") {
            let target = reasoning.get_or_insert_default();
            set_effort(target, Some(effort), &at.key("effort"))?;
        }
        // `output_format` is the older place of the same setting.
        format = config.take("format").or(format);
        config.lost(
            &["output_config.task_budget"],
            "target has no task budget",
            report,
        );
        config.finish(report);
    }
    let format = match format {
        None => Field::Absent,
        Some(format) => {
            let at = root.key("output_config");
            let at = at.key("format");
            let mut format = Fields::new(format, &at)?;
            format.take("type");
            let schema: Value = format.required("schema")?;
            format.finish(report);
            Field::Value(Format::JsonSchema {
                name: None,
                description: None,
                schema: json_bytes(&schema),
                // Claude always enforces the schema.
                strict: Field::Value(true),
            })
        }
    };

    let continuation = match body.take("thread") {
        None => Field::Absent,
        Some(thread) => {
            let at = root.key("thread");
            let mut thread = Fields::new(thread, &at)?;
            thread.take("type");
            let id = thread.get("previous_message_id")?;
            thread.finish(report);
            field(id.map(Continuation::PreviousMessage))
        }
    };
    let user = match body.take("metadata") {
        None => Field::Absent,
        Some(metadata) => {
            let at = root.key("metadata");
            let mut metadata = Fields::new(metadata, &at)?;
            let user = metadata.field("user_id")?;
            metadata.finish(report);
            user
        }
    };
    if let Some(policy) = body.take("billing_policy") {
        // Dropping this would charge someone other than the client asked for.
        if policy.get("bill_to").is_some_and(|to| to == "user_profile") {
            return Err(root
                .key("billing_policy")
                .error("target cannot bill the customer behind a user profile"));
        }
        report.ignored("billing_policy", "target bills the calling organization");
    }
    body.lost(
        &[
            "speed",
            "inference_geo",
            "fallbacks",
            "fallback_credit_token",
        ],
        "Claude-only delivery control",
        report,
    );
    body.ignored(
        &["diagnostics"],
        "does not affect the generated content",
        report,
    );

    let input = Input {
        model: body.get("model")?,
        instructions,
        items: Field::Value(items),
        multi_agent: Field::Absent,
        continuation,
        context: decode_context(&mut body, report)?,
        sampling: Sampling {
            max_output_tokens: body.field("max_tokens")?,
            temperature: body.field("temperature")?,
            top_p: body.field("top_p")?,
            top_k: body.field("top_k")?,
            stop: body.field("stop_sequences")?,
            ..Sampling::default()
        },
        reasoning: field(reasoning),
        output: OutputConfig {
            format,
            ..OutputConfig::default()
        },
        tools: field(Some(declared).filter(|tools| !tools.is_empty())),
        tool_choice,
        parallel_tool_calls,
        max_tool_calls: Field::Absent,
        safety: Vec::new(),
        stream: body.field("stream")?,
        stream_options: Field::Absent,
        background: Field::Absent,
        store: Field::Absent,
        service_tier: body.field("service_tier")?,
        user,
        safety_identifier: Field::Absent,
        metadata: Field::Absent,
    };
    body.finish(report);
    Ok(input)
}

fn decode_thinking(body: &mut Fields<'_>, report: &mut Report) -> Result<Option<Reasoning>> {
    let Some(thinking) = body.take("thinking") else {
        return Ok(None);
    };
    let at = body.at.key("thinking");
    let mut thinking = Fields::new(thinking, &at)?;
    let mut out = Reasoning::default();
    let kind: String = thinking.required("type")?;
    out.mode = Field::Value(match kind.as_str() {
        "enabled" => {
            out.budget = Field::Value(ThinkingBudget::Tokens(thinking.required("budget_tokens")?));
            ThinkingMode::Enabled
        }
        "disabled" => ThinkingMode::Disabled,
        "adaptive" => ThinkingMode::Adaptive,
        "between_tools" => ThinkingMode::BetweenTools,
        _ => return Err(at.key("type").error("unknown thinking mode")),
    });
    if let Some(display) = thinking.get::<String>("display")? {
        out.include_thoughts = Field::Value(display != "omitted");
        if matches!(display.as_str(), "updates" | "titles") {
            report.loss("thinking.display", "shown as an ordinary summary");
        }
    }
    thinking.lost(
        &["thinking.block_binding"],
        "binding checks belong to the Claude server that signed the blocks",
        report,
    );
    thinking.finish(report);
    Ok(Some(out))
}

fn decode_context(body: &mut Fields<'_>, report: &mut Report) -> Result<Context> {
    let container = match body.take("container") {
        None => Field::Absent,
        Some(Value::String(id)) => Field::Value(id),
        Some(container) => {
            let at = body.at.key("container");
            let mut container = Fields::new(container, &at)?;
            let id = container.field("id")?;
            container.lost(
                &["container.skills"],
                "skills belong to the upstream's container",
                report,
            );
            container.finish(report);
            id
        }
    };
    let mut edits = Vec::new();
    if let Some(management) = body.take("context_management") {
        let at = body.at.key("context_management");
        let mut management = Fields::new(management, &at)?;
        let parent = at.key("edits");
        for (index, edit) in management.array("edits")?.into_iter().enumerate() {
            edits.extend(decode_edit(edit, &parent.index(index), report)?);
        }
        management.finish(report);
    }
    Ok(Context {
        cache_control: field(decode_claude_cache(body, report)?),
        container,
        edits: field(Some(edits).filter(|edits| !edits.is_empty())),
        ..Context::default()
    })
}

fn decode_edit(value: Value, at: &Path<'_>, report: &mut Report) -> Result<Option<ContextEdit>> {
    let mut edit = Fields::new(value, at)?;
    let kind: String = edit.required("type")?;
    // Thresholds are `{type, value}`. `all` keeps everything, which needs no number.
    let amount = |value: Option<Value>| value.and_then(|value| value.get("value")?.as_u64());
    let out = match kind.as_str() {
        "compact_20260112" => {
            edit.lost(
                &["context_management.edits.pause_after_compaction"],
                "target has no pause after compaction",
                report,
            );
            ContextEdit::Compact {
                threshold_tokens: amount(edit.take("trigger")),
                instructions: edit.get("instructions")?,
            }
        }
        "clear_tool_uses_20250919" => {
            edit.lost(
                &[
                    "context_management.edits.trigger",
                    "context_management.edits.clear_at_least",
                    "context_management.edits.clear_tool_inputs",
                ],
                "conditions of tool use clearing are not carried",
                report,
            );
            ContextEdit::ClearToolUses {
                keep: amount(edit.take("keep")),
                exclude: edit.get("exclude_tools")?.unwrap_or_default(),
            }
        }
        "clear_thinking_20251015" => ContextEdit::ClearThinking {
            keep_turns: amount(edit.take("keep")),
        },
        _ => {
            report.loss("context_management.edits", "unknown context edit");
            return Ok(None);
        }
    };
    edit.finish(report);
    Ok(Some(out))
}
