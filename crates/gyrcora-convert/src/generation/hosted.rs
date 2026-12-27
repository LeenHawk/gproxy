//! Tools that the provider ran itself. A call and its result stay together and are
//! only shown as finished activity, so no client is asked to run them again.
use super::{
    request::tools::tool_name,
    stream::track::{message, part},
};
use gyrcora_ir::generation::{
    Content, Execution, Item, ItemBody, Json, Part, ToolCall, ToolClass, ToolInput, ToolName,
    ToolOutput, ToolResult, ToolSelector,
};
use gyrcora_protocol::Dialect;
use serde_json::{Value, json};
use std::sync::Arc;

/// The IR name of a hosted search over deferred tools.
pub(crate) const SEARCH: &str = "tool_search";

/// A result without an ID answers the first search that is still open, as OpenAI
/// omits the ID of its own searches.
fn answers(call: &ToolCall, result: &ToolResult) -> bool {
    match &result.call_id {
        Some(id) => call.call_id.as_ref() == Some(id),
        None => {
            call.tool.name == SEARCH
                && result
                    .tool
                    .as_ref()
                    .is_some_and(|tool| tool.name == call.tool.name)
        }
    }
}

fn hosted_call(item: &Item) -> Option<&ToolCall> {
    match &item.body {
        ItemBody::ToolCall(call) if matches!(call.execution, Execution::Server) => Some(call),
        _ => None,
    }
}

/// Gives the last item, a search result, the ID of its call. False without a call.
pub(crate) fn answer(items: &mut [Item]) -> bool {
    let Some((last, before)) = items.split_last_mut() else {
        return false;
    };
    let ItemBody::ToolResult(result) = &mut last.body else {
        return false;
    };
    let answered = |call: &ToolCall| {
        before.iter().any(|item| {
            matches!(&item.body, ItemBody::ToolResult(result) if result.call_id == call.call_id)
        })
    };
    let mut calls = before.iter().filter_map(hosted_call);
    match calls.find(|call| answers(call, result) && !answered(call)) {
        Some(call) => {
            result.call_id.clone_from(&call.call_id);
            true
        }
        None => false,
    }
}

/// The content of an item that holds one piece alone, as streams deliver code.
fn single(item: &Item) -> Option<&Content> {
    match &item.body {
        ItemBody::Message(message) => match message.content.as_slice() {
            [part] => Some(&part.body),
            _ => None,
        },
        _ => None,
    }
}

fn is_code(item: &Item) -> bool {
    matches!(single(item), Some(Content::ExecutableCode { .. }))
}

/// The bytes of a call or of code, which stay in memory while it waits.
pub(crate) fn size(item: &Item) -> usize {
    match &item.body {
        ItemBody::ToolCall(call) => match &call.input {
            ToolInput::Arguments(json) | ToolInput::Object(Json(json)) => json.len(),
            ToolInput::Search { queries } => queries.iter().map(String::len).sum(),
            _ => 0,
        },
        _ => match single(item) {
            Some(Content::ExecutableCode { code, .. }) => code.len(),
            _ => 0,
        },
    }
}

/// Calls and code of a stream that still wait for their results. The IR does not keep
/// the native ID of code, so it stands next to the item.
#[derive(Default)]
pub(crate) struct Pending(Vec<(Option<String>, Item)>);

impl Pending {
    /// Returns the item once nothing is missing, with a result behind its call.
    pub fn pass(&mut self, mut item: Item) -> Option<Item> {
        if hosted_call(&item).is_some() {
            self.0.push((None, item));
            return None;
        }
        let ItemBody::ToolResult(result) = &mut item.body else {
            return Some(item);
        };
        let open = |call: &Item| hosted_call(call).is_some_and(|call| answers(call, result));
        let Some(at) = self.0.iter().position(|(_, call)| open(call)) else {
            return Some(item);
        };
        let (_, call) = self.0.remove(at);
        let (ItemBody::ToolCall(call), id) = (call.body, call.id) else {
            return Some(item);
        };
        result.call_id.clone_from(&call.call_id);
        let ItemBody::ToolResult(result) = item.body else {
            return None;
        };
        let parts = vec![
            part(Content::ToolCall(call)),
            part(Content::ToolResult(result)),
        ];
        Some(message(id, None, parts))
    }

    /// The same for an item that can also be code or its result. A result belongs to
    /// the code with the same native ID. Without IDs, code runs in order.
    pub fn piece(&mut self, id: Option<String>, mut item: Item) -> Option<Item> {
        if is_code(&item) {
            self.0.push((id, item));
            return None;
        }
        if !matches!(single(&item), Some(Content::CodeResult { .. })) {
            return self.pass(item);
        }
        let open = |(known, item): &(Option<String>, Item)| *known == id && is_code(item);
        let Some(at) = self.0.iter().position(open) else {
            return Some(item);
        };
        let (_, mut run) = self.0.remove(at);
        if let (ItemBody::Message(run), ItemBody::Message(result)) = (&mut run.body, &mut item.body)
        {
            run.content.append(&mut result.content);
        }
        Some(run)
    }

    /// Calls and code that never got a result.
    pub fn rest(&mut self) -> impl Iterator<Item = Item> + use<> {
        std::mem::take(&mut self.0)
            .into_iter()
            .map(|(_, item)| item)
    }
}

/// What the client declared for a hosted search over its tools.
#[derive(Clone, Default)]
pub(crate) struct Searchable {
    /// Definitions that a Responses client gets back once a search found them.
    tools: Arc<Vec<(ToolSelector, Value)>>,
    /// Claude has two kinds of search, and the history must name the declared one.
    claude: Option<String>,
}

impl Searchable {
    pub fn new(client: Dialect, body: &Value) -> Self {
        let list = body["tools"].as_array().map_or(&[][..], Vec::as_slice);
        let mut out = Self::default();
        match client {
            Dialect::Claude => {
                let search = list.iter().find(|tool| {
                    let kind = tool["type"].as_str();
                    kind.is_some_and(|kind| kind.starts_with("tool_search_tool_"))
                });
                out.claude = search.and_then(|tool| tool["name"].as_str().map(Into::into));
            }
            Dialect::OpenAiResponses
                if list
                    .iter()
                    .any(|tool| tool["type"] == SEARCH && tool["execution"] != "client") =>
            {
                out.tools = Arc::new(list.iter().flat_map(definitions).collect());
            }
            _ => {}
        }
        out
    }

    /// The definition of a tool under the client's own name.
    pub fn find(&self, found: &ToolSelector) -> Option<Value> {
        let mut tools = self.tools.iter();
        let (_, tool) = tools.find(|(known, _)| {
            known.tool.name == found.tool.name
                && known.tool.namespace == found.tool.namespace
                && (found.class.is_none() || known.class == found.class)
        })?;
        Some(tool.clone())
    }

    pub fn claude(&self) -> &str {
        self.claude.as_deref().unwrap_or("tool_search_tool_bm25")
    }
}

/// The functions in a Responses declaration, each on its own. Other tools can hold
/// credentials, and no search returns them.
fn definitions(tool: &Value) -> Vec<(ToolSelector, Value)> {
    let selectors = selectors(tool);
    if tool["type"] != "namespace" {
        return selectors.map(|found| (found, tool.clone())).collect();
    }
    let members = tool["tools"].as_array().into_iter().flatten();
    let members = members.filter(|member| function(member, None).is_some());
    let one = |member: &Value| within(tool, member);
    selectors.zip(members.map(one)).collect()
}

/// A namespace with only one of its members, as a search returns it.
pub(crate) fn within(space: &Value, member: &Value) -> Value {
    json!({
        "type": "namespace", "name": space["name"],
        "description": space["description"], "tools": [member],
    })
}

fn function(tool: &Value, space: Option<&str>) -> Option<ToolSelector> {
    let class = match tool["type"].as_str()? {
        "function" => ToolClass::Function,
        "custom" => ToolClass::Custom,
        _ => return None,
    };
    Some(ToolSelector {
        class: Some(class),
        tool: ToolName {
            namespace: space.map(Into::into),
            name: tool["name"].as_str()?.into(),
        },
    })
}

fn selectors(tool: &Value) -> impl Iterator<Item = ToolSelector> {
    let space = tool["name"]
        .as_str()
        .filter(|_| tool["type"] == "namespace");
    let members = match space {
        Some(_) => tool["tools"].as_array().map_or(&[][..], Vec::as_slice),
        None => std::slice::from_ref(tool),
    };
    members.iter().filter_map(move |tool| function(tool, space))
}

/// The tools a hosted search found. Their definitions are part of the request.
pub(crate) fn found(tools: &[Value]) -> ToolOutput {
    ToolOutput::Found(tools.iter().flat_map(selectors).collect())
}

/// The content of Claude's `tool_search_tool_result`.
pub(crate) fn decode_found(content: &Value) -> ToolOutput {
    match content["tool_references"].as_array() {
        Some(list) => {
            let names = list.iter().filter_map(|found| found["tool_name"].as_str());
            ToolOutput::Found(names.map(|name| tool_name(name.into()).into()).collect())
        }
        None => ToolOutput::Error {
            code: content["error_code"].as_str().map(Into::into),
            message: "the tool search failed".into(),
        },
    }
}

/// `None` for a search that failed.
pub(crate) fn references(output: ToolOutput) -> Option<Vec<ToolSelector>> {
    match output {
        ToolOutput::Found(found) => Some(found),
        _ => None,
    }
}

/// The two blocks of a finished search.
pub(crate) fn claude_search(
    id: String,
    name: &str,
    input: Value,
    found: Option<Vec<String>>,
) -> [Value; 2] {
    let content = match found {
        Some(found) => {
            let found: Vec<_> = found
                .into_iter()
                .map(|name| json!({ "type": "tool_reference", "tool_name": name }))
                .collect();
            json!({ "type": "tool_search_tool_search_result", "tool_references": found })
        }
        None => json!({ "type": "tool_search_tool_result_error", "error_code": "unavailable" }),
    };
    [
        json!({ "type": "server_tool_use", "id": id, "name": name, "input": input }),
        json!({ "type": "tool_search_tool_result", "tool_use_id": id, "content": content }),
    ]
}

/// The two items of a finished search. OpenAI gives its own searches no call ID.
pub(crate) fn responses_search(arguments: Value, tools: Option<Vec<Value>>) -> [Value; 2] {
    let status = match tools {
        Some(_) => "completed",
        None => "incomplete",
    };
    [
        json!({
            "type": "tool_search_call", "call_id": null,
            "execution": "server", "status": status, "arguments": arguments,
        }),
        json!({
            "type": "tool_search_output", "call_id": null,
            "execution": "server", "status": status, "tools": tools.unwrap_or_default(),
        }),
    ]
}

pub(crate) fn mcp_error(text: String) -> Value {
    json!({ "type": "mcp_tool_execution_error", "content": [{ "type": "text", "text": text }] })
}

/// The readable text of an `mcp_call` error. Servers choose the form of `content`.
pub(crate) fn mcp_error_text(error: &Value) -> String {
    let text = error.as_str().or_else(|| error["message"].as_str());
    if let Some(text) = text.or_else(|| error["content"].as_str()) {
        return text.to_owned();
    }
    let blocks = error["content"].as_array().into_iter().flatten();
    let texts: Vec<_> = blocks.filter_map(|block| block["text"].as_str()).collect();
    match texts.is_empty() {
        true => "the MCP tool failed".into(),
        false => texts.join("\n"),
    }
}

/// Claude accepts fewer characters in IDs than others use. The client sends the ID back
/// with the result, so the same source always gives the same ID.
pub(crate) fn identifier(prefix: &str, id: String) -> String {
    let valid = |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-');
    // Claude also checks the prefix of its hosted tools.
    let named = prefix == "toolu_" || id.starts_with(prefix);
    if named && !id.is_empty() && id.bytes().all(valid) {
        return id;
    }
    let hex: String = id.bytes().map(|byte| format!("{byte:02x}")).collect();
    format!("{prefix}{hex}")
}

pub(crate) fn text_parts(parts: Vec<Part>) -> (Vec<String>, bool) {
    let count = parts.len();
    let texts: Vec<_> = parts
        .into_iter()
        .filter_map(|part| match part.body {
            Content::Text(text) => Some(text),
            _ => None,
        })
        .collect();
    let whole = texts.len() == count;
    (texts, whole)
}
