//! Functions that stand in for the built-in tools a Responses client runs itself.
use crate::generation::request::{controls::json_bytes, tools::function};
use gyrcora_ir::generation::{Builtin, Execution, Field, Json, Tool, ToolKind};
use gyrcora_protocol::openai::responses::{ApplyPatchOperation, LocalShellAction, ShellAction};
use serde_json::{Value, json};

/// Tools that only the client's own protocol has a declaration for.
pub(super) fn of(tool: &Tool) -> Option<Builtin> {
    match (&tool.kind, &tool.execution) {
        (ToolKind::ApplyPatch, _) => Some(Builtin::ApplyPatch),
        (ToolKind::Discovery { .. }, _) => Some(Builtin::ToolSearch),
        (ToolKind::Shell, Execution::Client) => match tool.name.as_str() {
            "shell" => Some(Builtin::Shell),
            "local_shell" => Some(Builtin::LocalShell),
            _ => None,
        },
        _ => None,
    }
}

pub(super) fn declare(builtin: Builtin, tool: &mut Tool) {
    let limit = |meaning: &str| json!({ "type": ["integer", "null"], "description": meaning });
    let (instruction, schema) = match builtin {
        Builtin::Shell => (
            "Run shell commands on the client's machine. Returns the stdout, stderr and \
             outcome of each command.",
            json!({
                "type": "object",
                "properties": {
                    "commands": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Commands to run, each in a shell of its own."
                    },
                    "timeout_ms": limit("Time limit of each command, in milliseconds."),
                    "max_output_length": limit("Largest output to return, in characters.")
                },
                "required": ["commands"],
                "additionalProperties": false
            }),
        ),
        Builtin::LocalShell => (
            "Run a command on the client's machine and return its output.",
            json!({
                "type": "object",
                "properties": {
                    "command": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "The program and its arguments."
                    },
                    "env": { "type": "object", "additionalProperties": { "type": "string" } },
                    "timeout_ms": limit("Time limit in milliseconds."),
                    "user": { "type": ["string", "null"] },
                    "working_directory": { "type": ["string", "null"] }
                },
                "required": ["command"],
                "additionalProperties": false
            }),
        ),
        Builtin::ApplyPatch => (
            "Create, update or delete one file on the client's machine. `diff` is required \
             to create or update a file and uses the V4A format: lines start with ` ` for \
             context, `-` for removed and `+` for added text, and `@@` with a nearby line \
             such as a function header starts a section. It has no file header and no line \
             numbers. Every line of a new file starts with `+`.",
            json!({
                "type": "object",
                "properties": {
                    "type": {
                        "type": "string",
                        "enum": ["create_file", "update_file", "delete_file"]
                    },
                    "path": { "type": "string" },
                    "diff": { "type": "string" }
                },
                "required": ["type", "path"],
                "additionalProperties": false
            }),
        ),
        Builtin::ToolSearch => (
            "Search the client's tools. Tools that it finds can be called afterwards.",
            json!({ "type": "object", "properties": {} }),
        ),
    };
    let description = tool.description.get_or_insert_default();
    if description.is_empty() {
        *description = instruction.into();
    } else if builtin != Builtin::ToolSearch {
        *description = format!("{instruction}\n\n{description}");
    }
    let mut kind = function(Some(schema), Field::Absent);
    if let (ToolKind::Discovery { parameters: known }, ToolKind::Function { parameters, .. }) =
        (&mut tool.kind, &mut kind)
        && matches!(known, Field::Value(_))
    {
        *parameters = std::mem::take(known);
    }
    tool.kind = kind;
}

/// The call as the model writes it. The action's type is not one of its arguments.
pub(super) fn arguments(builtin: Builtin, input: Json) -> Json {
    if builtin == Builtin::LocalShell
        && let Ok(Value::Object(mut action)) = serde_json::from_slice(&input.0)
        && action.remove("type").is_some()
    {
        return json_bytes(&action.into());
    }
    input
}

/// The native action of a call, or nothing if the model did not follow the schema.
pub(super) fn action(builtin: Builtin, arguments: &[u8]) -> Option<Json> {
    let positive = |limit: Option<i64>| limit.is_none_or(|limit| limit >= 0);
    let native = match builtin {
        Builtin::Shell => {
            let mut action: ShellAction = serde_json::from_slice(arguments).ok()?;
            action.rest.clear();
            // Clients read both limits, where null means their own default.
            let time = *action.timeout_ms.get_or_insert_default();
            let length = *action.max_output_length.get_or_insert_default();
            if action.commands.is_empty() || !positive(time) || !positive(length) {
                return None;
            }
            serde_json::to_value(action)
        }
        Builtin::LocalShell => {
            let mut action: Value = serde_json::from_slice(arguments).ok()?;
            let fields = action.as_object_mut()?;
            fields.insert("type".into(), "exec".into());
            let env = fields.entry("env").or_insert(Value::Null);
            if env.is_null() {
                *env = json!({});
            }
            let mut action: LocalShellAction = serde_json::from_value(action).ok()?;
            action.rest.clear();
            if action.command.is_empty() || !positive(action.timeout_ms.flatten()) {
                return None;
            }
            serde_json::to_value(action)
        }
        Builtin::ApplyPatch => {
            let mut operation = serde_json::from_slice(arguments).ok()?;
            let (path, rest) = match &mut operation {
                ApplyPatchOperation::Create(file) => (&file.path, &mut file.rest),
                ApplyPatchOperation::Update(file) => (&file.path, &mut file.rest),
                ApplyPatchOperation::Delete(file) => (&file.path, &mut file.rest),
            };
            rest.clear();
            if path.is_empty() {
                return None;
            }
            serde_json::to_value(operation)
        }
        Builtin::ToolSearch if arguments.iter().all(u8::is_ascii_whitespace) => Ok(json!({})),
        Builtin::ToolSearch => serde_json::from_slice(arguments),
    };
    let native = native.ok().filter(Value::is_object)?;
    Some(json_bytes(&native))
}
