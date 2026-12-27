//! Credentials of the upstream in the hands of a client that speaks another protocol.
//!
//! On the way out every credential is sealed by the gateway and takes the place where
//! the client's protocol keeps its own. Where a protocol has no place, such as for signed
//! calls in Claude and Responses, a reasoning item of its own carries it. On the way back
//! the sealed value opens only for the same caller, credential, model and operation, and
//! only next to the content it was issued for.
mod outgoing;
mod restore;
mod stream;

pub(super) use outgoing::protect;
pub(crate) use restore::restore;
pub(super) use stream::Guard;

use super::base64;
use crate::state::Vault;
use gyrcora_ir::{
    Origin,
    generation::{
        Content, Execution, Field, Input, Json, Part, Sealed, ThinkingMode, ToolCall, ToolInput,
        ToolName,
    },
    media::Source,
};
use gyrcora_protocol::Dialect;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::Arc;

/// Starts every sealed value, followed by its version.
const MAGIC: &[u8; 7] = b"gyrcora";
const VERSION: u8 = 1;
/// The magic in base64, without the last bits, which share a character with
/// the version. It reads the same in both alphabets.
const PREFIX: &str = "Z3lyY29yY";

#[derive(Serialize, Deserialize)]
struct Credential {
    format: String,
    value: String,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Carried {
    Thought {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        encrypted: Option<Credential>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        redacted: Option<Credential>,
        /// Lengths of the readable texts, which a client can have joined.
        texts: Vec<usize>,
        summary: bool,
        digest: String,
    },
    Call {
        /// The ID that the client was given.
        id: Option<String>,
        credential: Credential,
        digest: String,
    },
    Part {
        /// Where the signed text begins within the texts of the answer.
        start: usize,
        length: usize,
        credential: Credential,
        digest: String,
    },
    Result {
        credential: Credential,
        digest: String,
    },
    /// Code that the provider ran, with its result.
    Code {
        /// The ID of the client's item.
        id: String,
        code: Option<Credential>,
        result: Option<Credential>,
        /// The client sees neither the language nor every outcome.
        language: String,
        outcome: Option<String>,
        digest: String,
    },
}

impl Credential {
    fn new(sealed: Sealed) -> Option<Self> {
        Some(Self {
            format: sealed.source.format,
            value: String::from_utf8(sealed.value.into()).ok()?,
        })
    }

    /// The vault only opens what this target issued.
    fn restore(self, target: Dialect) -> Sealed {
        Sealed {
            source: Origin {
                format: self.format,
                issuer: Some(target.as_str().into()),
            },
            model: None,
            value: self.value.into(),
        }
    }
}

#[derive(Clone)]
struct Safe(Arc<dyn Vault>);

enum Opened {
    /// Not sealed by this gateway.
    Foreign,
    Refused,
    Carried(Carried),
}

impl Safe {
    fn seal(&self, format: &str, carried: &Carried) -> Option<Sealed> {
        let sealed = self.0.seal(&serde_json::to_vec(carried).ok()?)?;
        let token = [MAGIC.as_slice(), &[VERSION], &sealed].concat();
        Some(Sealed {
            source: Origin {
                format: format.into(),
                issuer: None,
            },
            model: None,
            value: base64::encode(&token).into(),
        })
    }

    fn open(&self, sealed: &Sealed) -> Opened {
        let Some(token) = std::str::from_utf8(&sealed.value)
            .ok()
            .filter(|token| token.starts_with(PREFIX))
        else {
            return Opened::Foreign;
        };
        let Some(token) = base64::decode(token) else {
            return Opened::Refused;
        };
        let Some(token) = token.strip_prefix(MAGIC) else {
            return Opened::Foreign;
        };
        let carried = token
            .strip_prefix(&[VERSION])
            .and_then(|sealed| self.0.open(sealed))
            .and_then(|plain| serde_json::from_slice(&plain).ok());
        carried.map_or(Opened::Refused, Opened::Carried)
    }

    fn digest(&self, content: &[u8]) -> String {
        base64::encode(&self.0.digest(content))
    }

    fn call(&self, call: &ToolCall) -> String {
        self.digest(&call_content(call_kind(call), &call.tool, &call.input))
    }
}

/// Tools of different kinds can share a name and the arguments on the upstream's wire.
pub(super) fn call_kind(call: &ToolCall) -> &'static str {
    match (&call.execution, &call.input) {
        (Execution::Server, _) => "hosted",
        (_, ToolInput::Text(_)) => "custom",
        (_, ToolInput::Builtin { .. }) => "builtin",
        _ => "function",
    }
}

/// What the client can send back, however it writes the JSON. The tool comes first, as a
/// JSON array that keeps its namespace apart from its name.
pub(super) fn call_content(kind: &str, tool: &ToolName, input: &ToolInput) -> Vec<u8> {
    let arguments = match input {
        ToolInput::Arguments(bytes) | ToolInput::Object(Json(bytes)) => {
            if bytes.iter().all(u8::is_ascii_whitespace) {
                b"{}".to_vec()
            } else {
                match serde_json::from_slice(bytes) {
                    Ok(value) => canonical(value).to_string().into_bytes(),
                    Err(_) => bytes.to_vec(),
                }
            }
        }
        ToolInput::Text(input) => canonical(serde_json::json!({ "input": input }))
            .to_string()
            .into_bytes(),
        ToolInput::Search { queries } => serde_json::json!(queries).to_string().into_bytes(),
        ToolInput::Builtin { input, .. } => match serde_json::from_slice(&input.0) {
            Ok(value) => canonical(present(value)).to_string().into_bytes(),
            Err(_) => input.0.to_vec(),
        },
        _ => Vec::new(),
    };
    let tool = serde_json::json!([kind, tool.namespace, tool.name]);
    let mut out = tool.to_string().into_bytes();
    out.extend(arguments);
    out
}

/// Clients leave out the options of an action that are null.
fn present(mut action: Value) -> Value {
    if let Value::Object(fields) = &mut action {
        fields.retain(|_, value| !value.is_null());
    }
    action
}

/// Key order and the notation of whole numbers do not survive every JSON library.
fn canonical(value: Value) -> Value {
    match value {
        Value::Object(fields) => {
            let mut fields: Vec<_> = fields
                .into_iter()
                .map(|(name, value)| (name, canonical(value)))
                .collect();
            fields.sort_by(|a, b| a.0.cmp(&b.0));
            Value::Object(fields.into_iter().collect())
        }
        Value::Array(values) => values.into_iter().map(canonical).collect(),
        Value::Number(number) => match number.as_f64() {
            Some(float)
                if number.is_f64()
                    && float.fract() == 0.0
                    && float.abs() < 9_007_199_254_740_992.0 =>
            {
                (float as i64).into()
            }
            _ => Value::Number(number),
        },
        value => value,
    }
}

/// The status that a Responses client is given for code with this outcome.
pub(super) fn code_status(outcome: Option<&str>) -> &'static str {
    match outcome {
        None | Some("ok") => "completed",
        Some(_) => "failed",
    }
}

/// What a Responses client can send back of code and its result. The status is the one
/// that the client was given unless it is known. None for any other content.
pub(super) fn code_content(status: Option<&str>, parts: &[Part]) -> Option<Vec<u8>> {
    let (code, result) = match parts {
        [code] => (code, None),
        [code, result] => match &result.body {
            Content::CodeResult { outcome, output } => (code, Some((outcome.as_str(), output))),
            _ => return None,
        },
        _ => return None,
    };
    let Content::ExecutableCode { code, .. } = &code.body else {
        return None;
    };
    let status = status.unwrap_or_else(|| code_status(result.map(|(outcome, _)| outcome)));
    let output = result.map(|(_, output)| output);
    Some(
        serde_json::json!([status, code, output])
            .to_string()
            .into_bytes(),
    )
}

/// None for content that cannot be compared after it was returned.
fn part_content(content: &Content) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut fields = |kind: u8, fields: [&[u8]; 2]| {
        out.push(kind);
        out.extend_from_slice(&(fields[0].len() as u64).to_le_bytes());
        out.extend_from_slice(fields[0]);
        out.extend_from_slice(fields[1]);
    };
    match content {
        Content::Text(text) => return Some(text.as_bytes().to_vec()),
        Content::ExecutableCode { language, code } => {
            fields(1, [language.as_bytes(), code.as_bytes()]);
        }
        Content::CodeResult { outcome, output } => {
            fields(2, [outcome.as_bytes(), output.as_bytes()]);
        }
        Content::Media(attachment) => match &attachment.media.source {
            Source::Inline(data) => fields(3, [b"", data]),
            Source::Uri(uri) | Source::FileId(uri) => fields(4, [b"", uri.as_bytes()]),
            Source::Stream(_) | Source::Managed(_) => return None,
        },
        _ => return None,
    }
    Some(out)
}

/// The text of a client with one reasoning field.
fn shown(texts: &[String], summary: bool) -> String {
    texts.join(if summary { SEPARATOR } else { "" })
}

const SEPARATOR: &str = "\n\n";

/// A client that is not Responses cannot ask for the ciphertext itself, and without it
/// the reasoning would be lost to the next turn.
pub(super) fn request(input: &mut Input, client: Dialect, upstream: Dialect) {
    if upstream != Dialect::OpenAiResponses || client == Dialect::OpenAiResponses {
        return;
    }
    let Field::Value(reasoning) = &mut input.reasoning else {
        return;
    };
    let on = match &reasoning.mode {
        Field::Value(ThinkingMode::Enabled | ThinkingMode::Adaptive) => true,
        Field::Value(ThinkingMode::Disabled | ThinkingMode::BetweenTools) => false,
        _ => {
            matches!(&reasoning.effort, Field::Value(effort) if effort != "none")
                || matches!(reasoning.budget, Field::Value(_))
                || matches!(reasoning.include_thoughts, Field::Value(true))
        }
    };
    if on {
        reasoning.include_encrypted_content = Field::Value(true);
    }
}
