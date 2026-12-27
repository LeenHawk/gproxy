//! Tools the vendor ran while answering, read from the items of the answer.
//! A stream has them twice: each when it is done, and all in the last event,
//! which some vendors leave empty.
use crate::{Meter, Metric::*};
use gyrcora_protocol::OperationKind;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeSet;

#[derive(Default)]
pub(crate) struct Tools {
    calls: u64,
    file_searches: u64,
    containers: BTreeSet<String>,
}

/// An output item of Responses or a content block of Claude.
#[derive(Deserialize)]
pub(crate) struct Item {
    #[serde(rename = "type")]
    kind: Option<String>,
    status: Option<String>,
    execution: Option<String>,
    container_id: Option<String>,
    environment: Option<Value>,
}

impl Item {
    pub fn of(value: &impl Serialize) -> Option<Self> {
        Self::deserialize(serde_json::to_value(value).ok()?).ok()
    }
}

impl Meter {
    pub(crate) fn item(&mut self, item: Item) {
        // A compacted history repeats the calls of earlier answers.
        if self.operation.kind() == OperationKind::CompactContent {
            return;
        }
        let shell = item
            .environment
            .as_ref()
            .and_then(|e| e["container_id"].as_str());
        let server = item.execution.as_deref() == Some("server");
        let container = match item.kind.as_deref() {
            Some("code_interpreter_call") => item.container_id.as_deref(),
            Some("shell_call") if shell.is_some() => shell,
            Some("tool_search_call") if server => None,
            Some(
                "web_search_call"
                | "file_search_call"
                | "image_generation_call"
                | "mcp_call"
                | "server_tool_use"
                | "mcp_tool_use",
            ) => None,
            _ => return,
        };
        if let Some(id) = container.filter(|id| !id.is_empty()) {
            self.tools.containers.insert(id.to_owned());
        }
        if item.status.as_deref() != Some("failed") {
            self.tools.calls += 1;
            let search = item.kind.as_deref() == Some("file_search_call");
            self.tools.file_searches += u64::from(search);
        }
    }

    /// All items of an answer, instead of those seen so far.
    pub(crate) fn items(&mut self, items: impl IntoIterator<Item = Item>) {
        let mut items = items.into_iter().peekable();
        if items.peek().is_some() {
            self.tools = Tools::default();
            items.for_each(|item| self.item(item));
        }
    }

    pub(crate) fn count_tools(&mut self) {
        let tools = std::mem::take(&mut self.tools);
        let counts = [
            (ToolCalls, tools.calls),
            (FileSearches, tools.file_searches),
            (CodeInterpreterSessions, tools.containers.len() as u64),
        ];
        for (metric, count) in counts.into_iter().filter(|(_, count)| *count > 0) {
            // The answer broke off before its usage.
            self.partial |= self.usage.quantities.is_empty();
            self.usage.quantities.insert(metric, count);
        }
    }
}
