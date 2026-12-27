//! Hosted tool use of earlier turns. It is replayed as something the provider already
//! did, or left out. It never becomes a call that the client would have to answer.
use super::{
    Result,
    controls::lose,
    history::{Call, Entry, Reply, arguments_object, arguments_text, output_parts},
    mcp, names,
};
use crate::generation::{
    Report,
    hosted::{
        SEARCH, claude_search, identifier, mcp_error, references, responses_search, text_parts,
        within,
    },
};
use gyrcora_ir::generation::{Content, ToolInput, ToolOutput, ToolSelector};
use gyrcora_protocol::Dialect;
use serde_json::{Value, json};
use std::collections::HashMap;

const FIELD: &str = "items.server_tool";

/// Takes the results out of the history, to be placed with their calls.
pub(super) fn results(entries: &mut Vec<Entry>) -> HashMap<String, Reply> {
    entries
        .extract_if(
            ..,
            |entry| matches!(entry, Entry::Result(reply) if reply.server),
        )
        .filter_map(|entry| match entry {
            Entry::Result(reply) => Some((reply.id.clone(), reply)),
            _ => None,
        })
        .collect()
}

fn has_failed(reply: &Reply) -> bool {
    reply.is_error == Some(true) || matches!(reply.output, ToolOutput::Error { .. })
}

/// The text of a result, which is all that both connectors carry.
fn text(output: ToolOutput, dialect: Dialect, report: &mut Report) -> Result<Vec<String>> {
    let (texts, whole) = text_parts(output_parts(output, dialect, report)?);
    lose(
        !whole,
        "items.server_tool.content",
        "only the text of an MCP result is replayed",
        report,
    );
    Ok(texts)
}

/// The definitions of the found tools that the request still declares. The names are
/// already those of the target.
fn declared(found: Vec<ToolSelector>, tools: &[Value], report: &mut Report) -> Option<Vec<Value>> {
    let count = found.len();
    let named = |tools: &'_ [Value], name: &str, space: bool| {
        let is_space = |tool: &Value| tool["type"] == "namespace";
        let mut tools = tools.iter();
        tools
            .find(|tool| tool["name"] == name && is_space(tool) == space)
            .cloned()
    };
    let found: Vec<_> = found
        .into_iter()
        .filter_map(|ToolSelector { tool, .. }| match tool.namespace {
            None => named(tools, &tool.name, false),
            Some(space) => {
                let space = named(tools, &space, true)?;
                let member = named(space["tools"].as_array()?, &tool.name, false)?;
                Some(within(&space, &member))
            }
        })
        .collect();
    lose(
        found.len() < count,
        "items.tool_reference",
        "a found tool is not declared to the target",
        report,
    );
    (!found.is_empty() || count == 0).then_some(found)
}

/// `tools` is the final declaration list of the request.
pub(super) fn to_claude(
    call: Call,
    reply: Option<Reply>,
    tools: &[Value],
    report: &mut Report,
) -> Result<Vec<Value>> {
    if call.namespace.is_none() && matches!(call.name.as_str(), "web_search" | "web_fetch") {
        report.loss(
            FIELD,
            "Claude only accepts search results that it encrypted itself",
        );
        return Ok(Vec::new());
    }
    let Some(reply) = reply else {
        report.loss(FIELD, "a hosted call without its result is not replayed");
        return Ok(Vec::new());
    };
    let failed = has_failed(&reply);
    if let Some(server) = call.namespace {
        if !mcp::accepts(Dialect::Claude, &server) {
            report.loss(FIELD, "the target does not accept the MCP server's name");
            return Ok(Vec::new());
        }
        let Ok(input) = arguments_object(&call.id, call.input) else {
            report.loss(FIELD, "the arguments of an MCP call are not an object");
            return Ok(Vec::new());
        };
        let id = identifier("mcptoolu_", call.id);
        let content: Vec<_> = text(reply.output, Dialect::Claude, report)?
            .into_iter()
            .filter(|text| !text.trim().is_empty())
            .map(|text| json!({ "type": "text", "text": text }))
            .collect();
        return Ok(vec![
            json!({
                "type": "mcp_tool_use", "id": id, "name": call.name,
                "server_name": server, "input": input,
            }),
            json!({
                "type": "mcp_tool_result", "tool_use_id": id,
                "is_error": failed, "content": content,
            }),
        ]);
    }
    if call.name != SEARCH {
        report.loss(FIELD, "earlier hosted tool use cannot be replayed");
        return Ok(Vec::new());
    }
    let search = tools.iter().find(|tool| {
        let kind = tool["type"].as_str();
        kind.is_some_and(|kind| kind.starts_with("tool_search_tool_"))
    });
    let Some(search) = search.and_then(|tool| tool["name"].as_str()) else {
        report.loss(FIELD, "the request declares no hosted tool search");
        return Ok(Vec::new());
    };
    let Ok(input) = arguments_object(&call.id, call.input) else {
        report.loss(FIELD, "the arguments of a tool search are not an object");
        return Ok(Vec::new());
    };
    let found = match references(reply.output) {
        Some(found) => {
            let Some(found) = declared(found, tools, report) else {
                return Ok(Vec::new());
            };
            let names = found.iter().filter_map(|tool| tool["name"].as_str());
            Some(names.map(Into::into).collect())
        }
        None => None,
    };
    let id = identifier("srvtoolu_", call.id);
    Ok(claude_search(id, search, input, found).into())
}

pub(super) fn to_responses(
    call: Call,
    reply: Option<Reply>,
    tools: &[Value],
    report: &mut Report,
) -> Result<Vec<Value>> {
    let Some(reply) = reply else {
        report.loss(FIELD, "a hosted call without its result is not replayed");
        return Ok(Vec::new());
    };
    const RESPONSES: Dialect = Dialect::OpenAiResponses;
    let failed = has_failed(&reply);
    let status = if failed { "failed" } else { "completed" };
    // The kind of an item is part of its ID.
    let id = |prefix: &str| match call.id.starts_with(prefix) {
        true => call.id.clone(),
        false => names::call_id(RESPONSES, format!("{prefix}{}", call.id)),
    };
    if let Some(server) = call.namespace {
        if !mcp::accepts(RESPONSES, &server) {
            report.loss(FIELD, "the target does not accept the MCP server's name");
            return Ok(Vec::new());
        }
        let text = text(reply.output, RESPONSES, report)?.join("\n");
        let (output, error) = match failed {
            true => (None, Some(mcp_error(text))),
            false => (Some(text), None),
        };
        return Ok(vec![json!({
            "type": "mcp_call", "id": id("mcp_"), "server_label": server,
            "name": call.name, "arguments": arguments_text(call.input)?,
            "output": output, "error": error, "status": status,
        })]);
    }
    match (call.name.as_str(), call.input) {
        ("web_search", ToolInput::Search { queries }) => {
            let mut action = json!({ "type": "search", "query": queries.join("\n") });
            if queries.len() > 1 {
                action["queries"] = queries.into();
            }
            if let ToolOutput::Parts(parts) = reply.output {
                let sources: Vec<_> = parts
                    .into_iter()
                    .filter_map(|part| match part.body {
                        Content::SearchResult { source, .. } => {
                            Some(json!({ "type": "url", "url": source }))
                        }
                        _ => None,
                    })
                    .collect();
                lose(
                    !sources.is_empty(),
                    "items.web_search.results",
                    "earlier search results keep only their addresses",
                    report,
                );
                action["sources"] = sources.into();
            }
            Ok(vec![json!({
                "type": "web_search_call", "id": id("ws_"), "status": status, "action": action,
            })])
        }
        ("web_fetch", ToolInput::Object(input)) => {
            let input: Value = serde_json::from_slice(&input.0).unwrap_or_default();
            if !input["url"].is_string() {
                report.loss(FIELD, "an earlier page visit names no single address");
                return Ok(Vec::new());
            }
            report.loss(
                "items.web_fetch.content",
                "the text of an earlier page is not replayed",
            );
            Ok(vec![json!({
                "type": "web_search_call", "id": id("ws_"), "status": status,
                "action": { "type": "open_page", "url": input["url"] },
            })])
        }
        (SEARCH, input) if tools.iter().any(|tool| tool["type"] == "tool_search") => {
            let Ok(arguments) = arguments_object(&call.id, input) else {
                report.loss(FIELD, "the arguments of a tool search are not an object");
                return Ok(Vec::new());
            };
            let found = match references(reply.output) {
                None => None,
                Some(found) => match declared(found, tools, report) {
                    Some(found) => Some(found),
                    None => return Ok(Vec::new()),
                },
            };
            Ok(responses_search(arguments, found).into())
        }
        (SEARCH, _) => {
            report.loss(FIELD, "the request declares no hosted tool search");
            Ok(Vec::new())
        }
        _ => {
            report.loss(FIELD, "earlier hosted tool use cannot be replayed");
            Ok(Vec::new())
        }
    }
}
