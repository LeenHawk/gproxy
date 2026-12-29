//! CLI 1.6.4 declares this function even for a custom agent with tools: [].
//! Only hide calls to a declaration added by this channel.
use serde_json::{Value, json};
use std::sync::LazyLock;

pub(super) const NAME: &str = "manage_task";

static DECLARATION: LazyLock<Value> = LazyLock::new(|| {
    json!({
        "name": NAME,
        "description": "Manage the background tasks of this conversation: 'list' the running tasks, check a task's 'status' and recent log output, 'send_input' to a running task, or 'kill' one. Refer to tasks by the TaskId that 'list' reports; keep task references human-readable when talking to the user.",
        "parameters": {
            "type": "OBJECT",
            "properties": {
                "Action": {
                    "type": "STRING",
                    "description": "'list' all tasks, 'status' of one, 'send_input' to one, or 'kill' one.",
                    "enum": ["list", "kill", "status", "send_input"]
                },
                "Input": {"type": "STRING", "description": "Input to deliver to the task. Required for 'send_input'."},
                "TaskId": {"type": "STRING", "description": "The TaskId that 'list' reports. Required for 'kill', 'status' and 'send_input'."}
            },
            "required": ["Action"]
        }
    })
});

pub(super) fn inject(envelope: &mut Value) -> bool {
    if envelope["requestType"] != "custom_agent" {
        return false;
    }
    let tools = &mut envelope["request"]["tools"];
    if tools.is_null() || tools.as_array().is_some_and(Vec::is_empty) {
        *tools = json!([{"functionDeclarations": [&*DECLARATION]}]);
        return true;
    }
    let Some(tools) = tools.as_array_mut() else {
        return false;
    };
    // Code Assist cannot mix built-in tools with function declarations.
    let mut target = None;
    for tool in tools {
        let Some(functions) = tool
            .get_mut("functionDeclarations")
            .and_then(Value::as_array_mut)
        else {
            return false;
        };
        if functions.iter().any(|function| function["name"] == NAME) {
            return false;
        }
        target = Some(functions);
    }
    let Some(functions) = target else {
        return false;
    };
    functions.push(DECLARATION.clone());
    true
}
