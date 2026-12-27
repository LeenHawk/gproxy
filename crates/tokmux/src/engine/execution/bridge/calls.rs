//! Tool calls that the client of a response has to answer.
use serde::Deserialize;
use serde_json::{Value, json, value::RawValue};

#[derive(Deserialize)]
pub(super) struct Item {
    #[serde(rename = "type")]
    kind: Option<String>,
    id: Option<String>,
    name: Option<String>,
    status: Option<String>,
    call_id: Option<String>,
    approval_request_id: Option<String>,
    execution: Option<String>,
    environment: Option<Environment>,
    #[serde(rename = "async")]
    asynchronous: Option<bool>,
}

#[derive(Deserialize)]
struct Environment {
    #[serde(rename = "type")]
    kind: Option<String>,
}

impl Item {
    pub fn read(item: &RawValue) -> Option<Self> {
        serde_json::from_str(item.get()).ok()
    }

    pub fn into_id(self) -> Option<String> {
        self.id
    }

    pub fn is_result(&self) -> bool {
        let kind = self.kind.as_deref().unwrap_or_default();
        kind.ends_with("_output") || kind == "mcp_approval_response"
    }

    /// Whether this item means anything without the credential that issued it.
    pub fn is_portable(&self) -> bool {
        !matches!(self.kind.as_deref(), Some("reasoning" | "compaction"))
    }
}

pub(super) struct Call {
    result: &'static str,
    /// The field of the result that names this call.
    field: &'static str,
    id: String,
    name: Option<String>,
    /// The response stays open for this result.
    pub asynchronous: bool,
}

impl Call {
    /// None for any other item, and for calls that run at the provider.
    /// `names` are the tools declared as asynchronous. A converted upstream
    /// does not repeat that in its calls.
    pub fn read(item: Item, names: &[String]) -> Option<Self> {
        if item.status.as_deref() == Some("incomplete") {
            return None;
        }
        let environment = item.environment.and_then(|e| e.kind);
        let result = match item.kind.as_deref()? {
            "function_call" => "function_call_output",
            "custom_tool_call" => "custom_tool_call_output",
            "computer_call" => "computer_call_output",
            "shell_call" if environment.as_deref() != Some("container_reference") => {
                "shell_call_output"
            }
            "apply_patch_call" => "apply_patch_call_output",
            "tool_search_call" if item.execution.as_deref() == Some("client") => {
                "tool_search_output"
            }
            "mcp_approval_request" => "mcp_approval_response",
            _ => return None,
        };
        let approval = result == "mcp_approval_response";
        Some(Self {
            result,
            field: if approval {
                "approval_request_id"
            } else {
                "call_id"
            },
            id: if approval { item.id } else { item.call_id }?,
            asynchronous: item.asynchronous == Some(true)
                || item.name.as_ref().is_some_and(|name| names.contains(name)),
            name: item.name,
        })
    }

    pub fn answered_by(&self, item: &Item) -> bool {
        let id = match self.field {
            "call_id" => &item.call_id,
            _ => &item.approval_request_id,
        };
        item.kind.as_deref() == Some(self.result) && id.as_deref() == Some(self.id.as_str())
    }

    /// The entry of `required_input` that asks for the result.
    pub fn required(&self) -> Value {
        let mut entry = json!({ "type": self.result, self.field: self.id });
        match self.result {
            "function_call_output" => entry["name"] = self.name.as_deref().into(),
            "tool_search_output" => entry["execution"] = "client".into(),
            _ => {}
        }
        entry
    }
}
