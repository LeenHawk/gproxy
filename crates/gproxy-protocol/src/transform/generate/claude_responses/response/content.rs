use crate::{
    Dialect,
    transform::{
        Report, TransformError,
        identity::{IdentityFlow, IdentityRole, OutputItemKind, SourceIdentity, TargetIdPolicy},
    },
    wire::{
        claude::{content as cc, generate_content as c},
        openai::responses as r,
    },
};

/// The thinking block a Claude client is shown for a Responses reasoning
/// item: its summary as text, and its id and ciphertext carried in the
/// signature (`openai:`, see `signature`) so a later request to a Responses
/// upstream replays the item; a carried Claude signature is restored as it
/// was. Reasoning with neither text nor ciphertext has nothing to show.
pub(crate) fn reasoning_thinking(reasoning: &r::ReasoningItem) -> Option<cc::ThinkingBlock> {
    let text = if reasoning.summary.is_empty() {
        reasoning
            .content
            .iter()
            .flatten()
            .map(|part| part.text.as_str())
            .collect::<String>()
    } else {
        reasoning
            .summary
            .iter()
            .map(|part| part.text.as_str())
            .collect::<Vec<_>>()
            .join("\n\n")
    };
    use crate::transform::generate::signature::{self, Carried};
    let encrypted = reasoning
        .encrypted_content
        .as_ref()
        .and_then(Option::as_deref)
        .filter(|v| !v.is_empty());
    let signature = match encrypted.map(Carried::parse) {
        // A Claude signature gproxy carried comes back as the native one.
        Some(Some(Carried::Claude(native))) if !native.is_empty() => native.to_owned(),
        // Another upstream's carried signature is not this upstream's to replay.
        Some(Some(_)) => signature::openai(&reasoning.id, None),
        Some(None) => signature::openai(&reasoning.id, encrypted),
        None if text.is_empty() => return None,
        None => signature::openai(&reasoning.id, None),
    };
    Some(cc::ThinkingBlock {
        type_: cc::ThinkingBlockType::Tag,
        signature,
        thinking: text,
        rest: Default::default(),
    })
}

pub(super) fn id(
    flow: &mut IdentityFlow,
    policy: &TargetIdPolicy,
    dialect: Dialect,
    from: IdentityRole,
    to: IdentityRole,
    source: Option<String>,
    index: u64,
) -> Result<String, TransformError> {
    if source.as_ref().is_some_and(String::is_empty) {
        return Err(TransformError::invalid_result(
            "identity",
            "empty native identity",
        ));
    }
    flow.resolve_as(
        from,
        to,
        SourceIdentity::new(dialect, source, index),
        policy,
    )
    .map(|h| h.emitted_id)
    .map_err(|e| TransformError::shape("identity", e.to_string()))
}

/// `declared` are the tools the Responses request declared, where a tool
/// search result finds the definitions of what it found.
#[allow(clippy::too_many_arguments)]
pub(super) fn to_responses(
    content: Vec<c::ResponseContentBlock>,
    incomplete: bool,
    refusal: bool,
    flow: &mut IdentityFlow,
    policy: &TargetIdPolicy,
    report: &mut Report,
    bindings: &crate::transform::generate::client_tools::Bindings,
    declared: &[r::Tool],
) -> Result<Vec<r::ResponseOutputItem>, TransformError> {
    let mut output = Vec::new();
    let mut calls = std::collections::BTreeSet::new();
    let mut mcp_calls = std::collections::BTreeMap::new();
    for (index, block) in content.into_iter().enumerate() {
        let index = index as u64;
        let item = match block {
            c::ResponseContentBlock::Text(block) => {
                if block
                    .citations
                    .as_ref()
                    .and_then(Option::as_ref)
                    .is_some_and(|v| !v.is_empty())
                {
                    report.omitted("content.citations","Claude source-document offsets and encrypted citation indexes need explicit target citation facts");
                }
                let part = if refusal {
                    r::OutputContent::Refusal(r::ResponseOutputRefusal {
                        type_: r::ResponseOutputRefusalType::ResponseOutputRefusal,
                        refusal: block.text,
                        rest: Default::default(),
                    })
                } else {
                    r::OutputContent::Text(r::ResponseOutputText {
                        type_: r::ResponseOutputTextType::ResponseOutputText,
                        text: block.text,
                        annotations: Vec::new(),
                        logprobs: Vec::new(),
                        rest: Default::default(),
                    })
                };
                r::ResponseOutputItem::Message(r::ResponseOutputMessage {
                    agent: None,
                    id: id(
                        flow,
                        policy,
                        Dialect::Claude,
                        IdentityRole::Message,
                        IdentityRole::OutputItem(OutputItemKind::Message),
                        None,
                        index,
                    )?,
                    content: vec![part],
                    role: r::OutputMessageRole::Assistant,
                    status: if incomplete {
                        r::OutputMessageStatus::Incomplete
                    } else {
                        r::OutputMessageStatus::Completed
                    },
                    phase: None,
                    type_: r::MessageType::Message,
                    rest: Default::default(),
                })
            }
            c::ResponseContentBlock::ToolUse(v)
                if v.toolset_name.as_ref().is_some_and(Option::is_some) =>
            {
                report.omitted(
                    "toolset_name",
                    "native toolset member has no target definition",
                );
                continue;
            }
            c::ResponseContentBlock::ToolUse(block) => {
                if block.name.is_empty() || !calls.insert(block.id.clone()) {
                    return Err(TransformError::invalid_result(
                        "content.tool_use",
                        "empty name or duplicate call ID",
                    ));
                }
                let call_id = id(
                    flow,
                    policy,
                    Dialect::Claude,
                    IdentityRole::ToolCall,
                    IdentityRole::ToolCall,
                    Some(block.id.clone()),
                    index,
                )?;
                let item_id = id(
                    flow,
                    policy,
                    Dialect::Claude,
                    IdentityRole::ToolCall,
                    IdentityRole::OutputItem(bindings.kind(&block.name)),
                    Some(block.id),
                    index,
                )?;
                let caller = block
                    .caller
                    .map(|v| {
                        v.map(|v| match v {
                            cc::Caller::Direct(_) => Ok(r::Caller::Direct(r::DirectCaller {
                                rest: Default::default(),
                            })),
                            cc::Caller::Server(_) | cc::Caller::Server20260120(_) => {
                                Err(TransformError::unsupported(
                                    "tool_use.caller",
                                    "server program identity requires invocation mapping",
                                ))
                            }
                        })
                        .transpose()
                    })
                    .map(crate::transform::optional)
                    .transpose()?
                    .flatten();
                let restored = crate::transform::optional(bindings.restore(r::FunctionCall {
                    agent: None,
                    async_: None,
                    type_: r::FunctionCallType::FunctionCall,
                    arguments: serde_json::to_string(&block.input)?,
                    call_id,
                    name: block.name,
                    id: Some(item_id),
                    namespace: None,
                    caller,
                    status: Some(if incomplete {
                        r::ItemStatus::Incomplete
                    } else {
                        r::ItemStatus::Completed
                    }),
                    rest: Default::default(),
                }))?;
                let Some(item) = restored else {
                    report.omitted("custom_tool.input", "tool call has no raw string input");
                    continue;
                };
                item
            }
            // The signature travels in encrypted_content behind the `claude:`
            // prefix, so the client sends it back and a later turn to a
            // Claude upstream restores the block; see `signature`.
            c::ResponseContentBlock::Thinking(block) => {
                r::ResponseOutputItem::Reasoning(r::ReasoningItem {
                    agent: None,
                    type_: r::ReasoningItemType::ReasoningItem,
                    id: id(
                        flow,
                        policy,
                        Dialect::Claude,
                        IdentityRole::Message,
                        IdentityRole::OutputItem(OutputItemKind::Reasoning),
                        None,
                        index,
                    )?,
                    summary: Vec::new(),
                    content: Some(vec![r::ReasoningContent {
                        type_: r::ReasoningTextType::ReasoningText,
                        text: block.thinking,
                        rest: Default::default(),
                    }]),
                    status: Some(if incomplete {
                        r::ReasoningStatus::Incomplete
                    } else {
                        r::ReasoningStatus::Completed
                    }),
                    encrypted_content: (!block.signature.is_empty()).then(|| {
                        Some(crate::transform::generate::signature::claude(
                            &block.signature,
                        ))
                    }),
                    rest: Default::default(),
                })
            }
            c::ResponseContentBlock::RedactedThinking(_) => {
                report.omitted("content.redacted_thinking","opaque Claude reasoning requires original-origin state retention; Responses cannot consume it");
                continue;
            }
            c::ResponseContentBlock::McpToolUse(block) => {
                if mcp_calls.insert(block.id.clone(), output.len()).is_some()
                    || !calls.insert(block.id.clone())
                {
                    return Err(TransformError::invalid_result(
                        "mcp_tool_use.id",
                        "duplicate native call ID",
                    ));
                }
                r::ResponseOutputItem::McpCall(super::mcp::call(block, index, flow, policy)?)
            }
            c::ResponseContentBlock::McpToolResult(block) => {
                let position = *mcp_calls
                    .get(&block.tool_use_id)
                    .ok_or_else(|| TransformError::missing_metadata("mcp_tool_result.call"))?;
                let Some(r::ResponseOutputItem::McpCall(call)) = output.get_mut(position) else {
                    unreachable!("registered MCP call position")
                };
                super::mcp::result(block, call, report)?;
                continue;
            }
            block @ (c::ResponseContentBlock::ServerToolUse(_)
            | c::ResponseContentBlock::ToolSearchToolResult(_)) => {
                let Some(item) = search_to_responses(block, index, flow, policy, declared)? else {
                    continue;
                };
                item
            }
            c::ResponseContentBlock::WebSearchToolResult(_)
            | c::ResponseContentBlock::WebFetchToolResult(_)
            | c::ResponseContentBlock::AdvisorToolResult(_)
            | c::ResponseContentBlock::CodeExecutionToolResult(_)
            | c::ResponseContentBlock::BashCodeExecutionToolResult(_)
            | c::ResponseContentBlock::TextEditorCodeExecutionToolResult(_)
            | c::ResponseContentBlock::ContainerUpload(_)
            | c::ResponseContentBlock::McpToolListing(_)
            | c::ResponseContentBlock::Compaction(_)
            | c::ResponseContentBlock::Fallback(_) => {
                continue;
            }
        };
        output.push(item);
    }
    Ok(output)
}

pub(super) struct ClaudeContent {
    pub blocks: Vec<c::ResponseContentBlock>,
    pub tools: bool,
    pub refusal: bool,
}

pub(super) fn to_claude(
    output: Vec<r::ResponseOutputItem>,
    completed: bool,
    searching: Option<cc::ServerToolName>,
    flow: &mut IdentityFlow,
    policy: &TargetIdPolicy,
    report: &mut Report,
) -> Result<ClaudeContent, TransformError> {
    let mut result = ClaudeContent {
        blocks: Vec::new(),
        tools: false,
        refusal: false,
    };
    let mut calls = std::collections::BTreeSet::new();
    for (index, item) in output.into_iter().enumerate() {
        if crate::transform::generate::multi_agent::omit_output(&item, report) {
            continue;
        }
        match item {
            r::ResponseOutputItem::Message(message) => {
                match message.status {
                    r::OutputMessageStatus::InProgress => {
                        return Err(TransformError::invalid_result(
                            "output.status",
                            "message is still in progress",
                        ));
                    }
                    r::OutputMessageStatus::Incomplete if completed => {
                        return Err(TransformError::invalid_result(
                            "output.status",
                            "completed response contains incomplete message",
                        ));
                    }
                    r::OutputMessageStatus::Completed | r::OutputMessageStatus::Incomplete => {}
                }
                if message.phase.is_some() {
                    report.omitted("output.phase", "Claude has no phase field");
                }
                for part in message.content {
                    let text = match part {
                        r::OutputContent::Text(text) => {
                            if !text.annotations.is_empty() {
                                report.omitted("output.annotations","Claude citations require original document or encrypted-index facts");
                            }
                            if !text.logprobs.is_empty() {
                                report.omitted("output.logprobs", "Claude has no logprob field");
                            }
                            text.text
                        }
                        r::OutputContent::Refusal(refusal) => {
                            result.refusal = true;
                            refusal.refusal
                        }
                    };
                    result
                        .blocks
                        .push(c::ResponseContentBlock::Text(c::ResponseTextBlock {
                            type_: c::ResponseTextBlockType::Tag,
                            text,
                            citations: None,
                            rest: Default::default(),
                        }));
                }
            }
            r::ResponseOutputItem::FunctionCall(call) => {
                if call.async_ == Some(true) {
                    report.omitted(
                        "output.async",
                        "target tool calls have no asynchronous continuation marker",
                    );
                }
                if call.name.is_empty() || !calls.insert(call.call_id.clone()) {
                    return Err(TransformError::invalid_result(
                        "output.function_call",
                        "empty name or duplicate call ID",
                    ));
                }
                if call.namespace.is_some() {
                    continue;
                }
                match call.status {
                    Some(r::ItemStatus::InProgress) => {
                        return Err(TransformError::invalid_result(
                            "output.status",
                            "tool call is in progress",
                        ));
                    }
                    Some(r::ItemStatus::Incomplete) if completed => {
                        return Err(TransformError::invalid_result(
                            "output.status",
                            "completed response contains incomplete call",
                        ));
                    }
                    Some(r::ItemStatus::Completed | r::ItemStatus::Incomplete) | None => {}
                }
                let arguments: serde_json::Value =
                    serde_json::from_str(&call.arguments).map_err(|e| {
                        TransformError::invalid_result("function_call.arguments", e.to_string())
                    })?;
                let serde_json::Value::Object(input) = arguments else {
                    continue;
                };
                let caller = call
                    .caller
                    .map(|v| {
                        v.map(|v| match v {
                            r::Caller::Direct(_) => Ok(cc::Caller::Direct(cc::DirectCaller {
                                rest: Default::default(),
                            })),
                            r::Caller::Program(_) => Err(TransformError::unsupported(
                                "function_call.caller",
                                "program identity requires invocation mapping",
                            )),
                        })
                        .transpose()
                    })
                    .map(crate::transform::optional)
                    .transpose()?
                    .flatten();
                let id = id(
                    flow,
                    policy,
                    Dialect::OpenAi,
                    IdentityRole::ToolCall,
                    IdentityRole::ToolCall,
                    Some(call.call_id),
                    index as u64,
                )?;
                result
                    .blocks
                    .push(c::ResponseContentBlock::ToolUse(c::ResponseToolUseBlock {
                        toolset_name: None,
                        type_: c::ResponseToolUseBlockType::Tag,
                        id,
                        input,
                        name: call.name,
                        caller,
                        rest: Default::default(),
                    }));
                result.tools = true;
            }
            r::ResponseOutputItem::Reasoning(reasoning) => {
                if matches!(reasoning.status, Some(r::ReasoningStatus::InProgress))
                    || completed && matches!(reasoning.status, Some(r::ReasoningStatus::Incomplete))
                {
                    return Err(TransformError::invalid_result(
                        "reasoning.status",
                        "nonterminal reasoning conflicts with response status",
                    ));
                }
                if let Some(block) = reasoning_thinking(&reasoning) {
                    result.blocks.push(c::ResponseContentBlock::Thinking(block));
                }
            }
            r::ResponseOutputItem::McpCall(call) => {
                if !calls.insert(call.id.clone()) {
                    return Err(TransformError::invalid_result(
                        "mcp_call.id",
                        "duplicate call identity",
                    ));
                }
                result.blocks.extend(super::mcp::to_claude(
                    call,
                    index as u64,
                    flow,
                    policy,
                    report,
                )?);
            }
            item @ (r::ResponseOutputItem::ToolSearchCall(_)
            | r::ResponseOutputItem::ToolSearchOutput(_)) => {
                result
                    .blocks
                    .extend(search(item, searching, index as u64, flow, policy, report)?);
            }
            r::ResponseOutputItem::FunctionCallOutput(_)
            | r::ResponseOutputItem::FileSearchCall(_)
            | r::ResponseOutputItem::WebSearchCall(_)
            | r::ResponseOutputItem::ComputerCall(_)
            | r::ResponseOutputItem::ComputerCallOutput(_)
            | r::ResponseOutputItem::Program(_)
            | r::ResponseOutputItem::ProgramOutput(_)
            | r::ResponseOutputItem::AdditionalTools(_)
            | r::ResponseOutputItem::MultiAgentCall(_)
            | r::ResponseOutputItem::MultiAgentCallOutput(_)
            | r::ResponseOutputItem::AgentMessage(_)
            | r::ResponseOutputItem::ConfigurationUpdate(_)
            | r::ResponseOutputItem::Compaction(_)
            | r::ResponseOutputItem::ImageGenerationCall(_)
            | r::ResponseOutputItem::CodeInterpreterCall(_)
            | r::ResponseOutputItem::LocalShellCall(_)
            | r::ResponseOutputItem::LocalShellCallOutput(_)
            | r::ResponseOutputItem::ShellCall(_)
            | r::ResponseOutputItem::ShellCallOutput(_)
            | r::ResponseOutputItem::ApplyPatchCall(_)
            | r::ResponseOutputItem::ApplyPatchCallOutput(_)
            | r::ResponseOutputItem::McpListTools(_)
            | r::ResponseOutputItem::McpApprovalRequest(_)
            | r::ResponseOutputItem::McpApprovalResponse(_)
            | r::ResponseOutputItem::CustomToolCall(_)
            | r::ResponseOutputItem::CustomToolCallOutput(_)
            | r::ResponseOutputItem::ReasoningDeadline(_)
            | r::ResponseOutputItem::CurrentTimeReminder(_)
            | r::ResponseOutputItem::ClockCall(_)
            | r::ResponseOutputItem::ClockCallOutput(_)
            | r::ResponseOutputItem::VideoMetadataCall(_)
            | r::ResponseOutputItem::VideoMetadataCallOutput(_)
            | r::ResponseOutputItem::VideoReadCall(_)
            | r::ResponseOutputItem::VideoReadCallOutput(_) => {
                continue;
            }
        }
    }
    Ok(result)
}

/// A tool search the upstream ran, as the Claude block that is one Claude
/// runs: a server tool use for the call, a tool search result for what it
/// found. A search run by the client has no Claude form.
pub(crate) fn search(
    item: r::ResponseOutputItem,
    declared: Option<cc::ServerToolName>,
    index: u64,
    flow: &mut IdentityFlow,
    policy: &TargetIdPolicy,
    report: &mut Report,
) -> Result<Option<c::ResponseContentBlock>, TransformError> {
    // What it found answers the call, under the id that call was given.
    let mut id = |source: String| {
        let known = SourceIdentity::new(Dialect::OpenAi, Some(source.clone()), 0);
        match flow.lookup_source(&known, IdentityRole::ToolCall) {
            Some(handle) => Ok(handle.emitted_id),
            None => id(
                flow,
                policy,
                Dialect::OpenAi,
                IdentityRole::ToolCall,
                IdentityRole::ToolCall,
                Some(source),
                index,
            ),
        }
    };
    Ok(Some(match item {
        r::ResponseOutputItem::ToolSearchCall(call)
            if call.execution == r::ToolExecution::Server =>
        {
            let serde_json::Value::Object(input) = call.arguments else {
                return Err(TransformError::invalid_result(
                    "tool_search_call.arguments",
                    "arguments are not an object",
                ));
            };
            if declared.is_none() {
                report.changed(
                    "tool_search_call",
                    "a search the request declared none for is shown as Claude's BM25 tool search",
                );
            }
            c::ResponseContentBlock::ServerToolUse(c::ResponseServerToolUseBlock {
                type_: c::ResponseServerToolUseBlockType::Tag,
                id: id(call.call_id.unwrap_or(call.id))?,
                input,
                name: declared.unwrap_or(cc::ServerToolName::ToolSearchToolBm25),
                caller: None,
                rest: Default::default(),
            })
        }
        r::ResponseOutputItem::ToolSearchOutput(found)
            if found.execution == r::ToolExecution::Server =>
        {
            let tool_references = found
                .tools
                .iter()
                .filter_map(|tool| match tool {
                    r::Tool::Function(tool) => Some(tool.name.clone()),
                    r::Tool::Custom(tool) => Some(tool.name.clone()),
                    _ => None,
                })
                .map(|tool_name| c::ResponseToolReferenceBlock {
                    type_: c::ResponseToolReferenceBlockType::Tag,
                    tool_name,
                    rest: Default::default(),
                })
                .collect();
            c::ResponseContentBlock::ToolSearchToolResult(c::ResponseToolSearchToolResultBlock {
                type_: c::ResponseToolSearchToolResultBlockType::Tag,
                content: c::ResponseToolSearchResultContent::Search(c::ResponseToolSearchResults {
                    type_: c::ResponseToolSearchResultsType::Tag,
                    tool_references,
                    rest: Default::default(),
                }),
                tool_use_id: id(found.call_id.unwrap_or(found.id))?,
                rest: Default::default(),
            })
        }
        _ => {
            report.omitted("tool_search", "a search the client ran has no Claude form");
            return Ok(None);
        }
    }))
}

/// A tool search Claude ran, as the Responses items of one the upstream ran:
/// a tool search call, and its output with the definitions of the tools it
/// found from those `declared`. Other server tools have no item here.
pub(crate) fn search_to_responses(
    block: c::ResponseContentBlock,
    index: u64,
    flow: &mut IdentityFlow,
    policy: &TargetIdPolicy,
    declared: &[r::Tool],
) -> Result<Option<r::ResponseOutputItem>, TransformError> {
    Ok(Some(match block {
        c::ResponseContentBlock::ServerToolUse(call)
            if matches!(
                call.name,
                cc::ServerToolName::ToolSearchToolRegex | cc::ServerToolName::ToolSearchToolBm25
            ) =>
        {
            let call_id = id(
                flow,
                policy,
                Dialect::Claude,
                IdentityRole::ToolCall,
                IdentityRole::ToolCall,
                Some(call.id.clone()),
                index,
            )?;
            let item_id = id(
                flow,
                policy,
                Dialect::Claude,
                IdentityRole::ToolCall,
                IdentityRole::OutputItem(OutputItemKind::ToolSearchCall),
                Some(call.id),
                index,
            )?;
            r::ResponseOutputItem::ToolSearchCall(r::ResponseToolSearchCall {
                agent: None,
                id: item_id,
                arguments: serde_json::Value::Object(call.input),
                call_id: Some(call_id),
                execution: r::ToolExecution::Server,
                status: r::ItemStatus::Completed,
                type_: r::ToolSearchCallType::ToolSearchCall,
                created_by: None,
                rest: Default::default(),
            })
        }
        c::ResponseContentBlock::ToolSearchToolResult(found) => {
            let known = SourceIdentity::new(Dialect::Claude, Some(found.tool_use_id.clone()), 0);
            let call_id = flow
                .lookup_source(&known, IdentityRole::ToolCall)
                .ok_or_else(|| TransformError::missing_metadata("tool search result paired call"))?
                .emitted_id;
            let item_id = id(
                flow,
                policy,
                Dialect::Claude,
                IdentityRole::ToolCall,
                IdentityRole::OutputItem(OutputItemKind::ToolSearchOutput),
                Some(found.tool_use_id),
                index,
            )?;
            let names = match found.content {
                c::ResponseToolSearchResultContent::Search(found) => found.tool_references,
                c::ResponseToolSearchResultContent::Error(_) => Vec::new(),
            };
            let tools = names
                .iter()
                .filter_map(|reference| {
                    declared.iter().find(|tool| match tool {
                        r::Tool::Function(tool) => tool.name == reference.tool_name,
                        r::Tool::Custom(tool) => tool.name == reference.tool_name,
                        _ => false,
                    })
                })
                .cloned()
                .collect();
            r::ResponseOutputItem::ToolSearchOutput(r::ResponseToolSearchOutput {
                agent: None,
                id: item_id,
                call_id: Some(call_id),
                execution: r::ToolExecution::Server,
                status: r::ItemStatus::Completed,
                tools,
                type_: r::ToolSearchOutputType::ToolSearchOutput,
                created_by: None,
                rest: Default::default(),
            })
        }
        _ => return Ok(None),
    }))
}
