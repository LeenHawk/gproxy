use super::usage;
use crate::{
    Applied as Report,
    generation::{
        request::fields::{Fields, Path},
        response::items::{self, calls_client, decode_tier},
    },
    interactions::{Result, steps},
};
use gyrcora_ir::generation::{Finish, GenerationError, Output, Status};
use serde_json::Value;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub(crate) fn decode(body: Value, report: &mut Report) -> Result<Output> {
    if let Some(error) = body.get("error").filter(|error| !error.is_null()) {
        return Ok(Output {
            status: Some(Status::Failed(failure(error))),
            ..Output::default()
        });
    }
    let root = Path::Root;
    let mut body = Fields::new(body, &root)?;
    let status: String = body.required("status")?;
    let errors = body.array("errors")?;
    let mut found = Vec::new();
    let at = root.key("steps");
    for (index, step) in body.array("steps")?.into_iter().enumerate() {
        let at = at.index(index);
        if let Some((kind, _)) = steps::decode(step, &at, &mut found, report)? {
            match kind.as_str() {
                "user_input" | "system_input" | "function_result" => {}
                "processing_call" | "processing_result" | "tool_search_call"
                | "tool_search_result" => {
                    report.loss("steps", "hosted tool activity without an equivalent");
                }
                _ => report.unknown(&format!("steps.{kind}")),
            }
        }
    }
    let calls = found.iter().any(calls_client);
    let token: Option<String> = body.get("continuation_token")?;
    let failed = |error: Option<&Value>| match error {
        Some(error) => failure(error),
        None => GenerationError {
            code: None,
            message: "the upstream interaction failed without details".into(),
            parameter: None,
        },
    };
    let mut status_of_response = None;
    let finish = match status.as_str() {
        "completed" | "requires_action" if calls => Finish::ToolCalls,
        "completed" => Finish::EndTurn,
        "incomplete" => Finish::TokenLimit,
        "requires_continuation" => {
            report.loss(
                "status",
                "an answer that could be continued reads as cut off by the output limit",
            );
            Finish::TokenLimit
        }
        "failed" => match blocked(errors.first()) {
            Some(finish) => finish,
            None => {
                status_of_response = Some(Status::Failed(failed(errors.first())));
                Finish::Other(status)
            }
        },
        "cancelled" => {
            status_of_response = Some(Status::Cancelled);
            Finish::Other(status)
        }
        "in_progress" => {
            status_of_response = Some(Status::InProgress);
            Finish::Other(status)
        }
        // Whatever the upstream waits for, the client was not told.
        _ => Finish::Other(status),
    };
    let mut candidate = items::candidate(0, found, finish);
    candidate.continuation_token = token;
    let output = Output {
        id: body.get("id")?,
        model: body.get("model")?,
        created_at: body
            .get::<String>("created")?
            .and_then(|created| time(&created)),
        status: status_of_response,
        candidates: vec![candidate],
        usage: usage::decode(body.take("usage"), report)?,
        service_tier: decode_tier(body.get("service_tier")?),
        ..Output::default()
    };
    // The resource repeats what the request asked for.
    for key in [
        "object",
        "updated",
        "agent",
        "agent_config",
        "input",
        "system_instruction",
        "tools",
        "generation_config",
        "response_format",
        "safety_settings",
        "cache_control",
        "labels",
        "previous_interaction_id",
        "environment",
        "environment_id",
        "webhook_config",
        "background",
        "store",
        "stream",
    ] {
        body.take(key);
    }
    body.finish(report);
    Ok(output)
}

pub(crate) fn failure(error: &Value) -> GenerationError {
    let field = |name: &str| match error.get(name)? {
        Value::String(text) if text.is_empty() => None,
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        _ => None,
    };
    GenerationError {
        code: field("status").or_else(|| field("code")),
        message: field("message")
            .or_else(|| error.as_str().map(str::to_owned))
            .unwrap_or_else(|| "the upstream interaction failed without details".into()),
        parameter: None,
    }
}

/// Filters end an interaction as a failure. Other protocols finish with a reason instead.
fn blocked(error: Option<&Value>) -> Option<Finish> {
    let code = error?.get("code")?.as_str()?;
    // The code may be a URI that ends with the name.
    let code = code.rsplit(['/', ':']).next()?.to_ascii_uppercase();
    Some(match code.replace('-', "_").as_str() {
        "CONTENT_BLOCKED"
        | "SAFETY"
        | "RECITATION"
        | "BLOCKLIST"
        | "PROHIBITED_CONTENT"
        | "SPII"
        | "MODEL_ARMOR"
        | "IMAGE_SAFETY"
        | "IMAGE_PROHIBITED_CONTENT"
        | "IMAGE_RECITATION" => Finish::Safety,
        "MALFORMED_FUNCTION_CALL"
        | "MALFORMED_TOOL_CALL"
        | "UNEXPECTED_TOOL_CALL"
        | "TOO_MANY_TOOL_CALLS" => Finish::InvalidToolCall,
        _ => return None,
    })
}

fn time(text: &str) -> Option<SystemTime> {
    let time = chrono::DateTime::parse_from_rfc3339(text).ok()?;
    UNIX_EPOCH.checked_add(Duration::from_secs(time.timestamp().try_into().ok()?))
}
