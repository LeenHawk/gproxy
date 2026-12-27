//! Stored files that a request body refers to. Only places where a protocol
//! defines a reference are read, so tool arguments cannot be mistaken for one.
//! A replacement leaves every other byte of the body as the caller sent it.
use crate::api::invalid;
use crate::{
    Error,
    convert::{file_id, media::files},
    protocol::{Dialect, Operation, OperationKind as Kind},
    transport::{Body, Request},
};
use bytes::Bytes;
use http::header::{CONTENT_ENCODING, CONTENT_TYPE};
use serde::{
    Deserialize,
    de::{Error as _, MapAccess, Visitor},
};
use serde_json::value::RawValue;
use std::ops::Range;

/// Each level is read again by the next one.
const MAX_DEPTH: usize = 16;

pub(super) struct Reference {
    /// Without the prefix or address that Gemini adds.
    pub id: String,
    slot: Slot,
    span: Range<usize>,
}

/// The object that is replaced, and the form its protocol gives to inline data.
#[derive(Clone, Copy)]
enum Slot {
    /// `input_file` of Responses and `file` of Chat.
    File,
    Image,
    Audio,
    ClaudeImage,
    ClaudeDocument,
    /// The whole part, because the field name changes.
    GeminiPart,
    Interaction,
    /// Only the upstream holding the file can resolve this place.
    Native,
}

pub(super) struct Edit {
    span: Range<usize>,
    json: String,
}

pub(super) struct Inline<'a> {
    pub name: Option<&'a str>,
    pub mime: Option<&'a str>,
    pub base64: &'a str,
}

impl Reference {
    pub fn accepts(&self, mime: Option<&str>) -> bool {
        let mime = mime.map(essence);
        let is = |prefix: &str| mime.as_ref().is_some_and(|mime| mime.starts_with(prefix));
        match self.slot {
            Slot::File => true,
            Slot::Image => is("image/"),
            Slot::Audio => is("audio/"),
            Slot::ClaudeImage => matches!(
                mime.as_deref(),
                Some("image/jpeg" | "image/png" | "image/gif" | "image/webp")
            ),
            Slot::ClaudeDocument => mime.as_deref() == Some("application/pdf") || is("text/"),
            Slot::GeminiPart | Slot::Interaction => mime.is_some(),
            Slot::Native => false,
        }
    }

    /// None if the content does not fit this place after all.
    pub fn inline(&self, body: &str, file: &Inline<'_>) -> Result<Option<Edit>, Error> {
        let object: &RawValue =
            serde_json::from_str(&body[self.span.clone()]).map_err(|_| malformed())?;
        let fields = Fields::read(object)?.ok_or_else(malformed)?;
        let mime = file.mime.unwrap_or("application/octet-stream");
        let url = || format!("data:{mime};base64,{}", file.base64);
        let mut out = Writer::default();
        match self.slot {
            Slot::File => {
                out.copy(&fields, &["file_id", "file_data", "file_url"]);
                if fields.is_absent("filename") {
                    out.text("filename", file.name.unwrap_or("file"));
                }
                out.text("file_data", &url());
            }
            Slot::Image => {
                out.copy(&fields, &["file_id", "image_url"]);
                out.text("image_url", &url());
            }
            Slot::Audio => {
                out.copy(&fields, &["file_id", "audio_url"]);
                out.text("audio_url", &url());
            }
            Slot::ClaudeDocument if essence(mime) != "application/pdf" => {
                let text =
                    files::decode_base64(file.base64).and_then(|b| String::from_utf8(b).ok());
                let Some(text) = text else {
                    return Ok(None);
                };
                out.text("type", "text");
                out.text("media_type", "text/plain");
                out.text("data", &text);
            }
            Slot::ClaudeImage | Slot::ClaudeDocument => {
                out.text("type", "base64");
                out.text("media_type", &essence(mime));
                out.text("data", file.base64);
            }
            Slot::GeminiPart => {
                out.copy(&fields, &FILE_DATA);
                let data = fields.any(&FILE_DATA)?.ok_or_else(malformed)?;
                let data = Fields::read(data)?.ok_or_else(malformed)?;
                let mut blob = Writer::default();
                let declared = data.any_text(&["mimeType", "mime_type"])?;
                blob.text("mimeType", declared.as_deref().unwrap_or(mime));
                if let Some(name) = data.any_text(&["displayName", "display_name"])? {
                    blob.text("displayName", &name);
                }
                blob.text("data", file.base64);
                out.json("inlineData", &blob.finish());
            }
            Slot::Interaction => {
                out.copy(&fields, &["uri", "data"]);
                if fields.is_absent("mime_type") {
                    out.text("mime_type", mime);
                }
                out.text("data", file.base64);
            }
            Slot::Native => return Ok(None),
        }
        Ok(Some(Edit {
            span: self.span.clone(),
            json: out.finish(),
        }))
    }
}

pub(super) fn apply(body: &str, mut edits: Vec<Edit>) -> Bytes {
    edits.sort_by_key(|edit| edit.span.start);
    let added: usize = edits.iter().map(|edit| edit.json.len()).sum();
    let mut out = String::with_capacity(body.len() + added);
    let mut copied = 0;
    for edit in edits {
        out.push_str(&body[copied..edit.span.start]);
        out.push_str(&edit.json);
        copied = edit.span.end;
    }
    out.push_str(&body[copied..]);
    out.into()
}

/// None if the operation cannot refer to files, or the body is still a stream.
pub(super) fn read(
    operation: Operation,
    request: &Request,
) -> Result<Option<(Bytes, Vec<Reference>)>, Error> {
    if names(operation).is_empty() {
        return Ok(None);
    }
    let Body::Complete(body) = &request.body else {
        return Ok(None);
    };
    let multipart = request.headers.get(CONTENT_TYPE).is_some_and(|value| {
        let kind = value.as_bytes().get(..10);
        kind.is_some_and(|kind| kind.eq_ignore_ascii_case(b"multipart/"))
    });
    // Forms carry the files themselves.
    if body.is_empty() || multipart {
        return Ok(None);
    }
    // A reference that cannot be read could belong to another caller.
    if request.headers.contains_key(CONTENT_ENCODING) {
        return Err(invalid("body", "expected an uncompressed JSON request"));
    }
    let found = scan_body(operation, body)?;
    Ok((!found.is_empty()).then(|| (body.clone(), found)))
}

pub(super) fn names(operation: Operation) -> &'static [&'static str] {
    use Dialect::{Claude, Gemini, OpenAi, OpenAiChat, OpenAiResponses};
    match (operation.dialect(), operation.kind()) {
        (OpenAiChat | Claude, Kind::GenerateContent | Kind::CountTokens)
        | (
            OpenAiResponses,
            Kind::GenerateContent
            | Kind::CountTokens
            | Kind::CompactContent
            | Kind::CreateConversation
            | Kind::CreateConversationItems,
        )
        | (OpenAi, Kind::EditImage | Kind::CreateVideo) => &["file_id"],
        (_, Kind::CreateInteraction) => &["uri"],
        (
            Gemini,
            Kind::GenerateContent
            | Kind::CountTokens
            | Kind::CreateEmbedding
            | Kind::BatchEmbedContents,
        ) => &["fileUri", "file_uri"],
        _ => &[],
    }
}

pub(super) fn scan_body(operation: Operation, body: &[u8]) -> Result<Vec<Reference>, Error> {
    use Dialect::*;
    let names = names(operation);
    let text = std::str::from_utf8(body).map_err(|_| malformed())?;
    // An escape can hide the name of a field.
    if !names.iter().any(|name| text.contains(name)) && !text.contains("\\u") {
        return Ok(Vec::new());
    }
    let root: &RawValue = serde_json::from_str(text).map_err(|_| malformed())?;
    let Some(root) = Fields::read(root)? else {
        return Err(malformed());
    };
    let mut scan = Scan {
        body: text,
        found: Vec::new(),
    };
    match operation.dialect() {
        _ if operation.kind() == Kind::CreateInteraction => {
            scan.each(&root, "input", 0, Scan::interaction)?;
        }
        Gemini => scan.gemini(&root, 0)?,
        Claude => scan.messages(&root, Scan::claude)?,
        OpenAiChat => scan.messages(&root, Scan::chat)?,
        OpenAiResponses => scan.responses(&root)?,
        OpenAi => {
            for name in ["images", "mask", "input_reference", "input_references"] {
                scan.each(&root, name, 0, Scan::image)?;
            }
        }
    }
    Ok(scan.found)
}

/// Inspect a single saved Responses item before routing the next turn.
pub(super) fn saved(item: &RawValue) -> Result<Vec<Reference>, Error> {
    let body = item.get();
    if !body.contains("file_id") && !body.contains("\\u") {
        return Ok(Vec::new());
    }
    let mut scan = Scan {
        body,
        found: Vec::new(),
    };
    scan.item(item, 0)?;
    Ok(scan.found)
}

const FILE_DATA: [&str; 2] = ["fileData", "file_data"];

struct Scan<'a> {
    body: &'a str,
    found: Vec<Reference>,
}

type Visit<'a> = fn(&mut Scan<'a>, &'a RawValue, usize) -> Result<(), Error>;

impl<'a> Scan<'a> {
    /// Visit a field that holds one object or a list of them.
    fn each(
        &mut self,
        fields: &Fields<'a>,
        name: &str,
        depth: usize,
        visit: Visit<'a>,
    ) -> Result<(), Error> {
        let Some(value) = fields.get(name) else {
            return Ok(());
        };
        if depth > MAX_DEPTH {
            return Err(invalid(name, "nested too deeply"));
        }
        match value.get().as_bytes().first() {
            Some(b'{') => visit(self, value, depth),
            Some(b'[') => {
                let list: Vec<&'a RawValue> =
                    serde_json::from_str(value.get()).map_err(|_| malformed())?;
                list.into_iter()
                    .try_for_each(|value| visit(self, value, depth))
            }
            _ => Ok(()),
        }
    }

    fn push(&mut self, id: &str, slot: Slot, object: &RawValue) {
        let start = object.get().as_ptr().addr() - self.body.as_ptr().addr();
        self.found.push(Reference {
            id: file_id(id).to_owned(),
            slot,
            span: start..start + object.get().len(),
        });
    }

    /// Replacements cannot overlap. `before` is the number of references
    /// known before the fields of this object were visited.
    fn outer(&self, before: usize, slot: Slot) -> Slot {
        match self.found.len() == before {
            true => slot,
            false => Slot::Native,
        }
    }

    fn messages(&mut self, root: &Fields<'a>, part: Visit<'a>) -> Result<(), Error> {
        let Some(messages) = root.get("messages") else {
            return Ok(());
        };
        let messages: Vec<&'a RawValue> =
            serde_json::from_str(messages.get()).map_err(|_| malformed())?;
        for message in messages {
            if let Some(message) = Fields::read(message)? {
                self.each(&message, "content", 0, part)?;
            }
        }
        Ok(())
    }

    fn chat(&mut self, part: &'a RawValue, _: usize) -> Result<(), Error> {
        let Some(part) = Fields::read(part)? else {
            return Ok(());
        };
        let Some(object) = part.get("file") else {
            return Ok(());
        };
        let Some(file) = Fields::read(object)? else {
            return Ok(());
        };
        if let Some(id) = file.text("file_id")? {
            let slot = match file.is_absent("file_data") {
                true => Slot::File,
                false => Slot::Native,
            };
            self.push(&id, slot, object);
        }
        Ok(())
    }

    fn responses(&mut self, root: &Fields<'a>) -> Result<(), Error> {
        for name in ["input", "items"] {
            self.each(root, name, 0, Self::item)?;
        }
        self.each(root, "tools", 0, Self::tool)?;
        if let Some(prompt) = root.get("prompt")
            && let Some(prompt) = Fields::read(prompt)?
            && let Some(variables) = prompt.get("variables")
            && let Some(variables) = Fields::read(variables)?
        {
            for (_, value) in &variables.0 {
                self.item(value, 0)?;
            }
        }
        Ok(())
    }

    /// An item, the output of a tool or one of their content parts.
    fn item(&mut self, object: &'a RawValue, depth: usize) -> Result<(), Error> {
        let Some(fields) = Fields::read(object)? else {
            return Ok(());
        };
        let before = self.found.len();
        for name in ["content", "output"] {
            self.each(&fields, name, depth + 1, Self::item)?;
        }
        if let Some(id) = fields.text("file_id")? {
            let slot = match fields.text("type")?.as_deref() {
                Some("input_file")
                    if fields.is_absent("file_data") && fields.is_absent("file_url") =>
                {
                    Slot::File
                }
                Some("input_image" | "computer_screenshot") if fields.is_absent("image_url") => {
                    Slot::Image
                }
                Some("input_audio") if fields.is_absent("audio_url") => Slot::Audio,
                _ => Slot::Native,
            };
            self.push(&id, self.outer(before, slot), object);
        }
        Ok(())
    }

    fn tool(&mut self, tool: &'a RawValue, _: usize) -> Result<(), Error> {
        let Some(tool) = Fields::read(tool)? else {
            return Ok(());
        };
        self.each(&tool, "input_image_mask", 0, Self::image)?;
        for name in ["container", "environment"] {
            let Some(object) = tool.get(name) else {
                continue;
            };
            if let Some(fields) = Fields::read(object)?
                && let Some(ids) = fields.get("file_ids")
            {
                let ids: Option<Vec<String>> = serde_json::from_str(ids.get())
                    .map_err(|_| invalid("tools.file_ids", "expected file IDs"))?;
                for id in ids.into_iter().flatten() {
                    self.push(&id, Slot::Native, object);
                }
            }
        }
        Ok(())
    }

    fn image(&mut self, object: &'a RawValue, _: usize) -> Result<(), Error> {
        if let Some(fields) = Fields::read(object)?
            && let Some(id) = fields.text("file_id")?
        {
            let slot = match fields.is_absent("image_url") {
                true => Slot::Image,
                false => Slot::Native,
            };
            self.push(&id, slot, object);
        }
        Ok(())
    }

    fn claude(&mut self, block: &'a RawValue, depth: usize) -> Result<(), Error> {
        let Some(fields) = Fields::read(block)? else {
            return Ok(());
        };
        let kind = fields.text("type")?;
        match kind.as_deref() {
            // The results of server tools name files that Claude itself created.
            Some("tool_result") => self.each(&fields, "content", depth + 1, Self::claude),
            Some("container_upload") => {
                if let Some(id) = fields.text("file_id")? {
                    self.push(&id, Slot::Native, block);
                }
                Ok(())
            }
            Some(kind @ ("image" | "document")) => {
                let Some(object) = fields.get("source") else {
                    return Ok(());
                };
                let Some(source) = Fields::read(object)? else {
                    return Ok(());
                };
                let before = self.found.len();
                self.each(&source, "content", depth + 1, Self::claude)?;
                if let Some(id) = source.text("file_id")? {
                    let slot = match (source.text("type")?.as_deref(), kind) {
                        (Some("file"), "image") => Slot::ClaudeImage,
                        (Some("file"), _) => Slot::ClaudeDocument,
                        _ => Slot::Native,
                    };
                    self.push(&id, self.outer(before, slot), object);
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }

    fn gemini(&mut self, root: &Fields<'a>, depth: usize) -> Result<(), Error> {
        for name in [
            "contents",
            "content",
            "systemInstruction",
            "system_instruction",
        ] {
            self.each(
                root,
                name,
                depth,
                |scan, content, depth| match Fields::read(content)? {
                    Some(content) => scan.each(&content, "parts", depth, Self::part),
                    None => Ok(()),
                },
            )?;
        }
        for name in [
            "generateContentRequest",
            "generate_content_request",
            "requests",
        ] {
            self.each(
                root,
                name,
                depth,
                |scan, request, depth| match Fields::read(request)? {
                    Some(request) => scan.gemini(&request, depth + 1),
                    None => Ok(()),
                },
            )?;
        }
        Ok(())
    }

    fn part(&mut self, object: &'a RawValue, depth: usize) -> Result<(), Error> {
        let Some(fields) = Fields::read(object)? else {
            return Ok(());
        };
        let before = self.found.len();
        if let Some(response) = fields.any(&["functionResponse", "function_response"])?
            && let Some(response) = Fields::read(response)?
        {
            self.each(&response, "parts", depth + 1, Self::part)?;
        }
        if let Some(file) = fields.any(&FILE_DATA)?
            && let Some(file) = Fields::read(file)?
            && let Some(uri) = file.any_text(&["fileUri", "file_uri"])?
            && let Some(id) = stored(&uri)
        {
            let inline = fields.any(&["inlineData", "inline_data"])?.is_none();
            let slot = match inline {
                true => Slot::GeminiPart,
                false => Slot::Native,
            };
            self.push(&id, self.outer(before, slot), object);
        }
        Ok(())
    }

    /// A step, a turn or one content object of an interaction.
    fn interaction(&mut self, object: &'a RawValue, depth: usize) -> Result<(), Error> {
        let Some(fields) = Fields::read(object)? else {
            return Ok(());
        };
        let before = self.found.len();
        for name in ["content", "result"] {
            self.each(&fields, name, depth + 1, Self::interaction)?;
        }
        let kind = fields.text("type")?;
        if matches!(
            kind.as_deref(),
            Some("image" | "audio" | "video" | "document")
        ) && let Some(uri) = fields.text("uri")?
            && let Some(id) = stored(&uri)
        {
            let slot = match fields.is_absent("data") {
                true => Slot::Interaction,
                false => Slot::Native,
            };
            self.push(&id, self.outer(before, slot), object);
        }
        Ok(())
    }
}

/// The ID of a file kept by the Gemini API, None for a public address or an
/// object in Google storage. Every spelling of the address must be recognized,
/// because the upstream resolves it with the credential of the gateway.
fn stored(uri: &str) -> Option<String> {
    let Ok(url) = url::Url::parse(uri.trim()) else {
        return Some(file_id(uri.trim()).to_owned());
    };
    let host = url.host_str()?.trim_end_matches('.');
    if !host.ends_with("generativelanguage.googleapis.com") {
        return None;
    }
    let mut segments = url.path_segments()?.skip_while(|part| *part != "files");
    let id = segments.nth(1).unwrap_or_default();
    let id = id.split(':').next().unwrap_or_default();
    // An unknown resource is refused like one of another caller.
    Some(if id.is_empty() { uri } else { id }.to_owned())
}

fn essence(mime: &str) -> String {
    let essence = mime.split(';').next().unwrap_or(mime);
    essence.trim().to_ascii_lowercase()
}

fn malformed() -> Error {
    invalid("body", "invalid JSON request")
}

/// One object, its values unread. Parsers disagree on which of two equal names
/// counts, so a repeated one is refused.
struct Fields<'a>(Vec<(String, &'a RawValue)>);

impl<'a> Fields<'a> {
    /// None for any other JSON value.
    fn read(value: &'a RawValue) -> Result<Option<Self>, Error> {
        if !value.get().starts_with('{') {
            return Ok(None);
        }
        let fields = serde_json::from_str(value.get());
        fields
            .map(Some)
            .map_err(|_| invalid("body", "duplicate or invalid field name"))
    }

    fn get(&self, name: &str) -> Option<&'a RawValue> {
        let (_, value) = self.0.iter().find(|(key, _)| key == name)?;
        Some(value)
    }

    fn is_absent(&self, name: &str) -> bool {
        self.get(name).is_none_or(|value| value.get() == "null")
    }

    /// The names are spellings of one field.
    fn any(&self, names: &[&str]) -> Result<Option<&'a RawValue>, Error> {
        let mut found = names.iter().filter_map(|name| self.get(name));
        let value = found.next();
        match found.next() {
            Some(_) => Err(invalid(names[0], "duplicate field")),
            None => Ok(value),
        }
    }

    fn text(&self, name: &str) -> Result<Option<String>, Error> {
        self.any_text(&[name])
    }

    fn any_text(&self, names: &[&str]) -> Result<Option<String>, Error> {
        match self.any(names)? {
            Some(value) if value.get().starts_with('"') => serde_json::from_str(value.get())
                .map(Some)
                .map_err(|_| malformed()),
            _ => Ok(None),
        }
    }
}

impl<'de: 'a, 'a> Deserialize<'de> for Fields<'a> {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Object;
        impl<'de> Visitor<'de> for Object {
            type Value = Vec<(String, &'de RawValue)>;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("an object")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut seen = std::collections::HashSet::new();
                let mut fields = Vec::new();
                while let Some((name, value)) = map.next_entry::<String, _>()? {
                    if !seen.insert(name.clone()) {
                        return Err(A::Error::custom("duplicate field"));
                    }
                    fields.push((name, value));
                }
                Ok(fields)
            }
        }
        deserializer.deserialize_map(Object).map(Self)
    }
}

#[derive(Default)]
struct Writer(String);

impl Writer {
    fn copy(&mut self, fields: &Fields<'_>, except: &[&str]) {
        for (name, value) in &fields.0 {
            if !except.contains(&name.as_str()) && value.get() != "null" {
                self.json(name, value.get());
            }
        }
    }

    fn text(&mut self, name: &str, value: &str) {
        self.json(name, &quote(value));
    }

    fn json(&mut self, name: &str, value: &str) {
        self.0.push(if self.0.is_empty() { '{' } else { ',' });
        self.0.push_str(&quote(name));
        self.0.push(':');
        self.0.push_str(value);
    }

    fn finish(mut self) -> String {
        self.0.push('}');
        self.0
    }
}

fn quote(text: &str) -> String {
    serde_json::to_string(text).expect("a string is valid JSON")
}
