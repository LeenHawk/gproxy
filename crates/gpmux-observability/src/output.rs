//! Identify actual model output on the observed side. Do not count role
//! announcements, heartbeats, usage, response creation or closing snapshots.
//!
//! One pass over the JSON reads only the fields that matter. Bodies and vectors
//! are skipped, strings are borrowed, and only the two identifiers are copied.
use crate::Format;
use serde::{
    Deserialize, Deserializer,
    de::{DeserializeSeed, Error, IgnoredAny, MapAccess, SeqAccess, Visitor},
};
use serde_json::Value;
use std::{
    borrow::Cow,
    fmt,
    mem::{swap, take},
};

/// Facts from one message. Attribution to a turn needs connection state.
#[derive(Debug, Default)]
pub struct Signal {
    /// Content, reasoning, a tool call or media was produced.
    pub output: bool,
    pub error: bool,
    /// A client message that asks for a turn.
    pub request: bool,
    pub rejected_request: bool,
    /// Tool JSON needs to be joined before redaction.
    pub arguments: bool,
    /// The server announced a response.
    pub start: bool,
    /// The turn or stream is over.
    pub end: bool,
    /// A choice, candidate or turn stopped generating. Others may continue, and
    /// usage may follow. Gemini streams over HTTP have no other terminator.
    pub generation_end: bool,
    /// Cancelled or incomplete. Gemini Live still sends the end separately.
    pub interrupted: bool,
    pub stream: Option<String>,
    pub response: Option<String>,
}

impl Signal {
    pub fn message(bytes: &[u8]) -> Self {
        if bytes == b"[DONE]" {
            return Self {
                end: true,
                ..Self::default()
            };
        }
        let mut signal = serde_json::Deserializer::from_slice(bytes)
            .deserialize_map(Event)
            .unwrap_or_default();
        if signal.error {
            // An error may refer to a failed create while the old turn continues.
            #[derive(Deserialize)]
            struct Failure<'a> {
                #[serde(borrow)]
                error: Detail<'a>,
            }
            #[derive(Deserialize)]
            struct Detail<'a> {
                code: &'a str,
            }
            if let Ok(e) = serde_json::from_slice::<Failure>(bytes) {
                signal.rejected_request = rejects_create(e.error.code);
            }
        }
        signal
    }

    pub fn json(v: &Value) -> Self {
        let mut signal = v.deserialize_map(Event).unwrap_or_default();
        signal.rejected_request =
            signal.error && v["error"]["code"].as_str().is_some_and(rejects_create);
        signal
    }
}

fn rejects_create(code: &str) -> bool {
    matches!(
        code,
        "conversation_already_has_active_response"
            | "response_in_progress"
            | "conversation_already_has_an_active_response"
    )
}

/// Top-level fields. The first four carry payloads and index `found`.
#[derive(Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(field_identifier, rename_all = "snake_case")]
enum Field {
    #[serde(
        rename = "content",
        alias = "choices",
        alias = "candidates",
        alias = "output",
        alias = "text",
        alias = "data"
    )]
    Body,
    Delta,
    #[serde(alias = "content_block")]
    Item,
    #[serde(rename = "audio", alias = "b64_json", alias = "partial_image_b64")]
    Media,
    Type,
    Error,
    Response,
    ResponseId,
    StreamId,
    Generate,
    #[serde(alias = "serverContent")]
    ServerContent,
    #[serde(alias = "toolCall")]
    ToolCall,
    #[serde(alias = "clientContent")]
    ClientContent,
    #[serde(alias = "realtimeInput")]
    RealtimeInput,
    #[serde(other)]
    Other,
}

/// The field that carries new output in an event of this type. Untyped messages
/// are Chat, Gemini and complete bodies.
fn payload(kind: &str) -> Option<Field> {
    Some(match kind {
        "" | "message" | "transcript.text.segment" => Field::Body,
        "content_block_start" | "response.output_item.added" => Field::Item,
        "speech.audio.delta"
        | "response.image_generation_call.partial_image"
        | "image_generation.partial_image"
        | "image_generation.completed"
        | "image_edit.partial_image"
        | "image_edit.completed" => Field::Media,
        // Transcripts of the user's speech are input.
        _ if kind.ends_with("delta") && !kind.contains(".input_") => Field::Delta,
        _ => return None,
    })
}

struct Event;

impl<'de> Visitor<'de> for Event {
    type Value = Signal;

    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("a JSON object")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Signal, A::Error> {
        let mut signal = Signal::default();
        let mut kind = Cow::Borrowed("");
        let mut found = [Found::default(); 4];
        let mut server = Turn::default();
        let mut tool_call = false;
        let mut generate = true;
        let mut error = false;
        let mut failed = false;
        while let Some(field) = map.next_key::<Field>()? {
            match field {
                Field::Type => {
                    kind = map.next_value::<Option<Text>>()?.unwrap_or_default().0;
                }
                // The type usually comes first, so other payloads are skipped.
                Field::Body | Field::Delta | Field::Item | Field::Media
                    if kind.is_empty() || payload(&kind) == Some(field) =>
                {
                    map.next_value_seed(Scan(&mut found[field as usize]))?;
                }
                Field::Error => {
                    error = map.next_value::<Option<IgnoredAny>>()?.is_some();
                }
                Field::Response => {
                    if let Some(response) = map.next_value::<Option<Response>>()? {
                        if response.id.is_some() {
                            signal.response = response.id;
                        }
                        match response.status.map(|s| s.0).as_deref() {
                            Some("failed") => failed = true,
                            Some("cancelled" | "incomplete") => signal.interrupted = true,
                            _ => {}
                        }
                    }
                }
                Field::ResponseId => {
                    if let Some(id) = map.next_value()? {
                        signal.response = Some(id);
                    }
                }
                Field::StreamId => signal.stream = map.next_value()?,
                Field::Generate => generate = map.next_value::<Option<bool>>()? != Some(false),
                Field::ServerContent => {
                    server = map.next_value::<Option<Turn>>()?.unwrap_or_default();
                }
                Field::ToolCall => tool_call = map.next_value::<Option<IgnoredAny>>()?.is_some(),
                Field::ClientContent => {
                    signal.request = map
                        .next_value::<Option<Turn>>()?
                        .is_some_and(|turn| turn.turn_complete == Some(true));
                }
                Field::RealtimeInput => {
                    signal.request = map
                        .next_value::<Option<RealtimeInput>>()?
                        .is_some_and(|input| input.activity_end.is_some());
                }
                _ => {
                    map.next_value::<IgnoredAny>()?;
                }
            }
        }

        let kind = &*kind;
        let found = payload(kind).map_or_else(Found::default, |field| found[field as usize]);
        signal.output = found.filled
            || tool_call
            || server.model_turn.filled
            || server.output_transcription.filled;
        signal.arguments = found.arguments || kind.contains("arguments.delta");
        signal.generation_end = found.finished || server.generation_complete == Some(true);
        signal.request |= kind == "response.create" && generate;
        signal.start = matches!(kind, "response.created" | "message_start");
        // Failed steering or input transcription also has an error, but the
        // response goes on.
        signal.error =
            failed || matches!(kind, "error" | "response.failed") || (kind.is_empty() && error);
        signal.interrupted |= server.interrupted == Some(true)
            || matches!(kind, "response.incomplete" | "response.cancelled");
        signal.end = signal.error
            || server.turn_complete == Some(true)
            || matches!(
                kind,
                "response.completed"
                    | "response.done"
                    | "response.incomplete"
                    | "response.cancelled"
                    | "message_stop"
                    | "session.closed"
            );
        Ok(signal)
    }
}

#[derive(Default, Deserialize)]
struct Text<'a>(#[serde(borrow)] Cow<'a, str>);

#[derive(Deserialize)]
struct Response<'a> {
    id: Option<String>,
    #[serde(borrow)]
    status: Option<Text<'a>>,
}

/// Gemini Live content, from either side.
#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Turn {
    #[serde(alias = "model_turn")]
    model_turn: Found,
    #[serde(alias = "output_transcription")]
    output_transcription: Found,
    #[serde(alias = "generation_complete")]
    generation_complete: Option<bool>,
    #[serde(alias = "turn_complete")]
    turn_complete: Option<bool>,
    interrupted: Option<bool>,
}

/// Without automatic voice detection, the end of activity asks for a turn.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RealtimeInput {
    #[serde(alias = "activity_end")]
    activity_end: Option<IgnoredAny>,
}

#[derive(Clone, Copy, Default)]
struct Found {
    filled: bool,
    finished: bool,
    arguments: bool,
}

impl<'de> Deserialize<'de> for Found {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let mut found = Self::default();
        Scan(&mut found).deserialize(deserializer)?;
        Ok(found)
    }
}

/// Fields inside a payload, in every dialect.
#[derive(Deserialize)]
#[serde(field_identifier, rename_all = "snake_case")]
enum Key {
    #[serde(
        alias = "text",
        alias = "thinking",
        alias = "reasoning",
        alias = "reasoning_content",
        alias = "reasoning_details",
        alias = "summary",
        alias = "refusal",
        alias = "transcript",
        alias = "audio",
        alias = "data",
        alias = "b64_json",
        alias = "delta",
        alias = "message",
        alias = "parts",
        alias = "inline_data",
        alias = "inlineData"
    )]
    Content,
    #[serde(alias = "partial_json", alias = "tool_calls")]
    Arguments,
    /// Any value counts. The name comes before the arguments.
    #[serde(
        rename = "function",
        alias = "custom",
        alias = "function_call",
        alias = "functionCall",
        alias = "tool_call",
        alias = "toolCall",
        alias = "executable_code",
        alias = "executableCode",
        alias = "file_data",
        alias = "fileData"
    )]
    Tool,
    Type,
    #[serde(
        rename = "finish_reason",
        alias = "finishReason",
        alias = "stop_reason"
    )]
    Finish,
    #[serde(other)]
    Other,
}

/// Look for the first non-empty output, then skip the rest.
struct Scan<'a>(&'a mut Found);

impl<'de> DeserializeSeed<'de> for Scan<'_> {
    type Value = ();

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
        deserializer.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for Scan<'_> {
    type Value = ();

    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("a JSON value")
    }

    fn visit_str<E: Error>(self, value: &str) -> Result<(), E> {
        self.0.filled |= !value.is_empty();
        Ok(())
    }

    fn visit_unit<E: Error>(self) -> Result<(), E> {
        Ok(())
    }

    fn visit_bool<E: Error>(self, _: bool) -> Result<(), E> {
        Ok(())
    }

    fn visit_i64<E: Error>(self, _: i64) -> Result<(), E> {
        Ok(())
    }

    fn visit_u64<E: Error>(self, _: u64) -> Result<(), E> {
        Ok(())
    }

    fn visit_f64<E: Error>(self, _: f64) -> Result<(), E> {
        Ok(())
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
        while seq.next_element_seed(Scan(&mut *self.0))?.is_some() {}
        Ok(())
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
        while let Some(key) = map.next_key::<Key>()? {
            match key {
                Key::Arguments => {
                    self.0.arguments = true;
                    map.next_value_seed(Scan(&mut *self.0))?;
                }
                Key::Content if !self.0.filled => map.next_value_seed(Scan(&mut *self.0))?,
                Key::Tool if !self.0.filled => {
                    self.0.arguments = true;
                    self.0.filled = map.next_value::<Option<IgnoredAny>>()?.is_some();
                }
                Key::Type if !self.0.filled => {
                    self.0.filled = map
                        .next_value::<Option<Text>>()?
                        .is_some_and(|t| t.0.ends_with("_call") || t.0.ends_with("tool_use"));
                }
                Key::Finish => {
                    self.0.finished |= map
                        .next_value::<Option<Text>>()?
                        .is_some_and(|t| !t.0.is_empty());
                }
                _ => {
                    map.next_value::<IgnoredAny>()?;
                }
            }
        }
        Ok(())
    }
}

/// Bytes of an unfinished event that may be carried over to the next chunk.
const LIMIT: usize = 256 * 1024;

/// A bounded metadata reader for arbitrarily split SSE and newline JSON.
/// An event within one chunk is read in place. Otherwise, only the unfinished
/// event is retained. An event over the limit is skipped up to its end.
pub struct OutputReader {
    sse: bool,
    /// The start of an unfinished line.
    line: Vec<u8>,
    /// The data lines of an unfinished event. The first keeps its field name.
    data: Vec<u8>,
    /// The previous byte was CR, so LF belongs to the same line ending.
    cr: bool,
    /// The current line started in an earlier chunk, even if it was skipped.
    partial: bool,
    /// The current event has started.
    open: bool,
    skip: bool,
}

impl OutputReader {
    pub fn new(format: &Format) -> Option<Self> {
        matches!(format, Format::Sse | Format::JsonLines).then(|| Self {
            sse: matches!(format, Format::Sse),
            line: Vec::new(),
            data: Vec::new(),
            cr: false,
            partial: false,
            open: false,
            skip: false,
        })
    }

    /// Returns true at a complete event boundary, where a log segment can end.
    pub fn push(&mut self, mut bytes: &[u8], mut observe: impl FnMut(Signal)) -> bool {
        // The first data line of the event, copied only if the event goes on.
        let mut first: &[u8] = &[];
        while !bytes.is_empty() {
            if take(&mut self.cr) && bytes[0] == b'\n' {
                bytes = &bytes[1..];
                continue;
            }
            let Some(end) = bytes.iter().position(|b| matches!(b, b'\r' | b'\n')) else {
                self.partial = true;
                self.open = true;
                if !self.skip && self.line.len() + self.data.len() + bytes.len() <= LIMIT {
                    self.line.extend_from_slice(bytes);
                } else {
                    self.skip = true;
                    self.line.clear();
                    self.data.clear();
                }
                break;
            };
            let line = &bytes[..end];
            self.cr = bytes[end] == b'\r';
            bytes = &bytes[end + 1..];
            let partial = take(&mut self.partial);
            if (partial || !self.data.is_empty() || !first.is_empty())
                && self.line.len() + self.data.len() + first.len() + line.len() > LIMIT
            {
                self.skip = true;
            }

            if self.sse && (partial || !line.is_empty()) {
                self.open = true;
                if self.skip {
                    continue;
                }
                if partial {
                    self.line.extend_from_slice(line);
                    if self.data.is_empty() && data_field(&self.line).is_some() {
                        swap(&mut self.data, &mut self.line);
                    } else {
                        append(&mut self.data, &self.line);
                    }
                    self.line.clear();
                } else if data_field(line).is_some() {
                    if first.is_empty() && self.data.is_empty() {
                        first = line;
                    } else {
                        append(&mut self.data, take(&mut first));
                        append(&mut self.data, line);
                    }
                }
                continue;
            }

            if !self.skip {
                let data = if !self.sse {
                    if partial {
                        self.line.extend_from_slice(line);
                        Some(self.line.as_slice())
                    } else {
                        Some(line)
                    }
                } else if self.data.is_empty() {
                    data_field(first)
                } else {
                    data_field(&self.data)
                };
                if let Some(data) = data
                    && !data.is_empty()
                {
                    observe(Signal::message(data));
                }
            }
            first = &[];
            self.line.clear();
            self.data.clear();
            self.open = false;
            self.skip = false;
        }
        if !self.skip && self.line.len() + self.data.len() + first.len() <= LIMIT {
            self.data.extend_from_slice(first);
        } else {
            self.line.clear();
            self.data.clear();
            self.skip = true;
        }
        !self.open
    }
}

fn data_field(line: &[u8]) -> Option<&[u8]> {
    let data = line.strip_prefix(b"data:")?;
    Some(data.strip_prefix(b" ").unwrap_or(data))
}

/// Add a raw line, if it is a data field.
fn append(data: &mut Vec<u8>, line: &[u8]) {
    let Some(value) = data_field(line) else {
        return;
    };
    if data.is_empty() {
        data.extend_from_slice(line);
    } else {
        data.push(b'\n');
        data.extend_from_slice(value);
    }
}
