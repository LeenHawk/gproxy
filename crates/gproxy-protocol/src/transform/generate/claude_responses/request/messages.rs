use crate::transform::generate::prompt_cache as cache;
use crate::transform::generate::signature::Carried;
use crate::{
    transform::{
        Report, TransformError,
        identity::{IdentityFlow, IdentityRole, OutputItemKind, SourceIdentity, TargetIdPolicy},
    },
    wire::{claude::content as c, openai::responses as r},
};

fn easy(role: r::MessageRole, content: r::MessageContent) -> r::InputItem {
    r::InputItem::Easy(r::EasyInputMessage::builder(content, role).build())
}

/// A Claude history as Responses input. `tools` are the request's tools as
/// Responses declares them, where a tool search result finds its definitions.
pub(crate) fn to_responses(
    messages: Vec<c::Message>,
    tools: &[r::Tool],
    flow: &mut IdentityFlow,
    policy: &TargetIdPolicy,
    report: &mut Report,
) -> Result<Vec<r::InputItem>, TransformError> {
    let mut out = Vec::new();
    let mut calls = std::collections::BTreeMap::new();
    let mut mcp = std::collections::BTreeMap::new();
    let mut searches = std::collections::BTreeMap::new();
    let mut ordinal = 0;
    let mut used = std::collections::BTreeSet::new();
    for message in messages {
        let role = match message.role {
            c::Role::User => r::MessageRole::User,
            c::Role::Assistant => r::MessageRole::Assistant,
            c::Role::System => r::MessageRole::System,
        };
        let blocks = match message.content {
            c::MessageContent::Absent => continue,
            c::MessageContent::Text(text) => {
                out.push(easy(role, r::MessageContent::Text(text)));
                continue;
            }
            c::MessageContent::Blocks(blocks) => blocks,
        };
        for block in blocks {
            match block {
                c::ContentBlock::Text(text) => {
                    let content = if text.cache_control.is_some() {
                        r::MessageContent::Parts(vec![r::InputContent::Text(
                            cache::responses_text(text),
                        )])
                    } else {
                        r::MessageContent::Text(text.text)
                    };
                    out.push(easy(role, content))
                }
                c::ContentBlock::Image(image) => {
                    if role != r::MessageRole::User {
                        continue;
                    }
                    out.push(easy(
                        role,
                        r::MessageContent::Parts(vec![super::media::image(image)?]),
                    ));
                }
                c::ContentBlock::Document(doc) => {
                    if role != r::MessageRole::User {
                        continue;
                    }
                    out.push(easy(
                        role,
                        r::MessageContent::Parts(vec![super::media::document(doc)?]),
                    ));
                }
                c::ContentBlock::ToolUse(v) if v.toolset_name.is_some() => {
                    report.omitted(
                        "toolset_name",
                        "native toolset member has no target definition",
                    );
                    continue;
                }
                c::ContentBlock::ToolUse(call) => {
                    if call
                        .caller
                        .as_ref()
                        .is_some_and(|caller| !matches!(caller, c::Caller::Direct(_)))
                    {
                        continue;
                    }
                    if role != r::MessageRole::Assistant
                        || call.id.is_empty()
                        || !used.insert(call.id.clone())
                        || !call.input.is_object()
                    {
                        return Err(TransformError::shape(
                            "tool_use",
                            "assistant object tool call requires unique nonempty id",
                        ));
                    }
                    let source =
                        SourceIdentity::new(crate::Dialect::Claude, Some(call.id.clone()), ordinal);
                    let call_id = flow
                        .resolve_as(
                            IdentityRole::ToolCall,
                            IdentityRole::ToolCall,
                            source.clone(),
                            policy,
                        )
                        .map_err(|e| TransformError::shape("identity", e.to_string()))?
                        .emitted_id;
                    let item_id = flow
                        .resolve_as(
                            IdentityRole::ToolCall,
                            IdentityRole::OutputItem(OutputItemKind::FunctionCall),
                            source,
                            policy,
                        )
                        .map_err(|e| TransformError::shape("identity", e.to_string()))?
                        .emitted_id;
                    ordinal += 1;
                    calls.insert(call.id, call_id.clone());
                    out.push(r::InputItem::FunctionCall(
                        r::FunctionCall::builder(
                            r::FunctionCallType::FunctionCall,
                            serde_json::to_string(&call.input)?,
                            call_id,
                            call.name,
                        )
                        .id(item_id)
                        .build(),
                    ));
                }
                c::ContentBlock::ToolResult(v) if v.toolset_name.is_some() => {
                    report.omitted(
                        "toolset_name",
                        "native toolset member has no target definition",
                    );
                    continue;
                }
                c::ContentBlock::ToolResult(result) => {
                    if role != r::MessageRole::User {
                        return Err(TransformError::shape(
                            "tool_result.role",
                            "tool results require user role",
                        ));
                    }
                    let call_id = calls
                        .get(&result.tool_use_id)
                        .cloned()
                        .or_else(|| {
                            flow.lookup_source(
                                &SourceIdentity::new(
                                    crate::Dialect::Claude,
                                    Some(result.tool_use_id),
                                    0,
                                ),
                                IdentityRole::ToolCall,
                            )
                            .map(|v| v.emitted_id)
                        })
                        .ok_or_else(|| {
                            TransformError::missing_metadata("tool_result call binding")
                        })?;
                    let mut output = super::media::result_to_responses(
                        result
                            .content
                            .unwrap_or(c::ToolResultContent::Text(String::new())),
                    )?;
                    if result.is_error == Some(true) {
                        match &mut output {
                            r::FunctionOutput::Text(text) => {
                                *text = format!("Tool error:\n{text}");
                                report.changed(
                                    "tool_result.is_error",
                                    "error status represented in text",
                                );
                            }
                            r::FunctionOutput::Content(parts) => parts.insert(
                                0,
                                r::FunctionOutputContent::Text(
                                    r::FunctionOutputText::builder(
                                        r::ResponseInputTextType::ResponseInputText,
                                        "Tool error:".into(),
                                    )
                                    .build(),
                                ),
                            ),
                        }
                    }
                    if let Some(control) = &result.cache_control {
                        super::media::cache_result(&mut output, control);
                    }
                    out.push(r::InputItem::FunctionCallOutput(
                        r::FunctionCallOutput::builder(
                            r::FunctionCallOutputType::FunctionCallOutput,
                            output,
                        )
                        .call_id(Some(call_id))
                        .build(),
                    ));
                }
                c::ContentBlock::McpToolUse(call) => {
                    if call.id.is_empty() || !used.insert(call.id.clone()) {
                        return Err(TransformError::shape(
                            "mcp.id",
                            "empty or duplicate MCP call",
                        ));
                    }
                    let id = flow
                        .resolve_as(
                            IdentityRole::ToolCall,
                            IdentityRole::ToolCall,
                            SourceIdentity::new(
                                crate::Dialect::Claude,
                                Some(call.id.clone()),
                                ordinal,
                            ),
                            policy,
                        )
                        .map_err(|e| TransformError::shape("mcp.identity", e.to_string()))?
                        .emitted_id;
                    ordinal += 1;
                    mcp.insert(call.id, out.len());
                    out.push(r::InputItem::McpCall(
                        r::McpCall::builder(
                            r::McpCallType::McpCall,
                            id,
                            serde_json::to_string(&call.input)?,
                            call.name,
                            call.server_name,
                        )
                        .build(),
                    ));
                }
                c::ContentBlock::McpToolResult(result) => {
                    let index = mcp.remove(&result.tool_use_id).ok_or_else(|| {
                        TransformError::missing_metadata("MCP result paired call")
                    })?;
                    let r::InputItem::McpCall(call) = &mut out[index] else {
                        unreachable!("tracked MCP position")
                    };
                    let text = result.content.map(|content| match content {
                        c::McpResultContent::Text(text) => text,
                        c::McpResultContent::Blocks(blocks) => blocks
                            .into_iter()
                            .filter_map(|v| match v {
                                c::McpResultContentBlock::Text(v) => Some(v.text),
                                c::McpResultContentBlock::Image(_) => {
                                    report.omitted(
                                        "mcp_tool_result.content.image",
                                        "MCP call output is text",
                                    );
                                    None
                                }
                            })
                            .collect::<Vec<_>>()
                            .join(""),
                    });
                    if result.is_error == Some(true) {
                        let text =
                            text.ok_or_else(|| TransformError::missing_metadata("MCP error text"))?;
                        call.error = Some(Some(r::McpToolCallError::Detailed(
                            r::McpToolCallErrorDetails::Execution {
                                content: serde_json::Value::String(text),
                                rest: Default::default(),
                            },
                        )));
                        call.status = Some(r::McpCallStatus::Failed);
                    } else {
                        call.output = text.map(Some);
                        call.status = Some(r::McpCallStatus::Completed);
                    }
                }
                // Reasoning a Responses upstream returned goes back as the
                // reasoning item it was, with its ciphertext; see `signature`.
                c::ContentBlock::Thinking(thinking)
                    if matches!(
                        Carried::parse(&thinking.signature),
                        Some(Carried::OpenAi { .. })
                    ) =>
                {
                    let Some(Carried::OpenAi { id, encrypted }) =
                        Carried::parse(&thinking.signature)
                    else {
                        unreachable!("matched by the guard")
                    };
                    if encrypted.is_empty() {
                        report.omitted(
                            "thinking",
                            "reasoning returned without ciphertext has nothing to replay",
                        );
                        continue;
                    }
                    let id = if id.is_empty() {
                        let id = flow
                            .resolve_as(
                                IdentityRole::OutputItem(OutputItemKind::Reasoning),
                                IdentityRole::OutputItem(OutputItemKind::Reasoning),
                                SourceIdentity::new(crate::Dialect::Claude, None, ordinal),
                                policy,
                            )
                            .map_err(|e| TransformError::shape("identity", e.to_string()))?
                            .emitted_id;
                        ordinal += 1;
                        id
                    } else {
                        id.to_owned()
                    };
                    let summary = if thinking.thinking.is_empty() {
                        Vec::new()
                    } else {
                        vec![
                            r::SummaryText::builder(
                                r::SummaryTextType::SummaryText,
                                thinking.thinking,
                            )
                            .build(),
                        ]
                    };
                    let mut item =
                        r::ReasoningItem::builder(r::ReasoningItemType::ReasoningItem, id, summary)
                            .build();
                    item.encrypted_content = Some(Some(encrypted.to_owned()));
                    out.push(r::InputItem::Reasoning(item));
                }
                // A signature carried from another upstream (a Gemini thought)
                // only goes back to that upstream; this one would refuse it.
                c::ContentBlock::Thinking(thinking)
                    if crate::transform::generate::signature::is_carried(&thinking.signature) =>
                {
                    report.omitted(
                        "thinking",
                        "a signature carried from another upstream only goes back to that upstream",
                    );
                }
                c::ContentBlock::Thinking(thinking) => {
                    let id = flow
                        .resolve_as(
                            IdentityRole::OutputItem(OutputItemKind::Reasoning),
                            IdentityRole::OutputItem(OutputItemKind::Reasoning),
                            SourceIdentity::new(crate::Dialect::Claude, None, ordinal),
                            policy,
                        )
                        .map_err(|e| TransformError::shape("identity", e.to_string()))?
                        .emitted_id;
                    ordinal += 1;
                    let mut item = r::ReasoningItem::builder(
                        r::ReasoningItemType::ReasoningItem,
                        id,
                        Vec::new(),
                    )
                    .build();
                    item.content = Some(vec![
                        r::ReasoningContent::builder(
                            r::ReasoningTextType::ReasoningText,
                            thinking.thinking,
                        )
                        .build(),
                    ]);
                    report.omitted(
                        "thinking.signature",
                        "a Claude signature has no meaning to a Responses upstream",
                    );
                    out.push(r::InputItem::Reasoning(item));
                }
                c::ContentBlock::RedactedThinking(_) => {
                    return Err(TransformError::missing_metadata(
                        "redacted Claude reasoning has no Responses form",
                    ));
                }
                c::ContentBlock::ServerToolUse(call)
                    if matches!(
                        call.name,
                        c::ServerToolName::ToolSearchToolRegex
                            | c::ServerToolName::ToolSearchToolBm25
                    ) =>
                {
                    if call.id.is_empty() || !used.insert(call.id.clone()) {
                        return Err(TransformError::shape(
                            "server_tool_use.id",
                            "empty or duplicate tool search call",
                        ));
                    }
                    let id = flow
                        .resolve_as(
                            IdentityRole::ToolCall,
                            IdentityRole::ToolCall,
                            SourceIdentity::new(
                                crate::Dialect::Claude,
                                Some(call.id.clone()),
                                ordinal,
                            ),
                            policy,
                        )
                        .map_err(|e| TransformError::shape("tool_search.identity", e.to_string()))?
                        .emitted_id;
                    ordinal += 1;
                    searches.insert(call.id, id.clone());
                    let mut item = r::ToolSearchCall::builder(
                        r::ToolSearchCallType::ToolSearchCall,
                        call.input,
                    )
                    .build();
                    item.call_id = Some(Some(id));
                    item.execution = Some(r::ToolExecution::Server);
                    item.status = Some(Some(r::ItemStatus::Completed));
                    out.push(r::InputItem::ToolSearchCall(item));
                }
                c::ContentBlock::ToolSearchToolResult(result) => {
                    let id = searches.get(&result.tool_use_id).cloned().ok_or_else(|| {
                        TransformError::missing_metadata("tool search result paired call")
                    })?;
                    let found = match result.content {
                        c::ToolSearchResultContent::Search(found) => found.tool_references,
                        c::ToolSearchResultContent::Error(_) => {
                            report.changed(
                                "tool_search_tool_result.error",
                                "a failed search is a search that found no tools",
                            );
                            Vec::new()
                        }
                    };
                    // What it found are tools the request declares, deferred.
                    let found = found.iter().filter_map(|reference| {
                        tools.iter().find(|tool| {
                            matches!(tool, r::Tool::Function(tool) if tool.name == reference.tool_name)
                        })
                    });
                    let mut item = r::ToolSearchOutput::builder(
                        r::ToolSearchOutputType::ToolSearchOutput,
                        found.cloned().collect(),
                    )
                    .build();
                    item.call_id = Some(Some(id));
                    item.execution = Some(r::ToolExecution::Server);
                    item.status = Some(Some(r::ItemStatus::Completed));
                    out.push(r::InputItem::ToolSearchOutput(item));
                }
                c::ContentBlock::ServerToolUse(_)
                | c::ContentBlock::SearchResult(_)
                | c::ContentBlock::WebSearchToolResult(_)
                | c::ContentBlock::WebFetchToolResult(_)
                | c::ContentBlock::AdvisorToolResult(_)
                | c::ContentBlock::CodeExecutionToolResult(_)
                | c::ContentBlock::BashCodeExecutionToolResult(_)
                | c::ContentBlock::TextEditorCodeExecutionToolResult(_)
                | c::ContentBlock::ContainerUpload(_)
                | c::ContentBlock::McpToolListing(_)
                | c::ContentBlock::Compaction(_)
                | c::ContentBlock::MidConversationSystem(_)
                | c::ContentBlock::ToolAddition(_)
                | c::ContentBlock::ToolRemoval(_)
                | c::ContentBlock::Fallback(_) => {
                    continue;
                }
            }
        }
    }
    Ok(out)
}
