//! Configured URLs that replace the channel's own URL for one operation.
use crate::{Failure, Target};
use gyrcora_protocol::{
    Dialect, Operation, OperationKind as Kind, wire::openai::realtime::RealtimeRoute,
};
use std::collections::HashMap;

/// The path prefix of the resource that an operation names in its URL.
fn collection(operation: Operation) -> Option<&'static str> {
    let gemini = operation.dialect() == Dialect::Gemini;
    Some(match operation.kind() {
        Kind::RetrieveConversation
        | Kind::UpdateConversation
        | Kind::DeleteConversation
        | Kind::ListConversationItems
        | Kind::CreateConversationItems
        | Kind::RetrieveConversationItem
        | Kind::DeleteConversationItem => "/conversations/",
        Kind::RetrieveResponse | Kind::CancelResponse | Kind::DeleteResponse => "/responses/",
        Kind::RetrieveFile | Kind::RetrieveFileContent | Kind::DeleteFile => "/files/",
        Kind::RetrieveVideo if gemini => "/operations/",
        Kind::DownloadVideoContent if gemini => "/files/",
        Kind::RetrieveVideo | Kind::DeleteVideo | Kind::DownloadVideoContent => "/videos/",
        Kind::RetrieveInteraction | Kind::CancelInteraction | Kind::DeleteInteraction => {
            "/interactions/"
        }
        Kind::GetVoice | Kind::DeleteVoice => "/voices/",
        Kind::HangupRealtimeCall => "/calls/",
        Kind::HangupLiveSession => "/sessions/",
        _ => return None,
    })
}

fn segment<'a>(path: &'a str, prefix: &str) -> Option<&'a str> {
    let start = path.find(prefix)? + prefix.len();
    let segment = path[start..].split('/').next()?;
    let segment = segment.strip_suffix(":download").unwrap_or(segment);
    (!matches!(segment, "" | "." | "..")).then_some(segment)
}

#[derive(PartialEq, Eq)]
enum Part {
    Text(Box<str>),
    Model,
    Id,
    Item,
}

struct Template {
    parts: Vec<Part>,
    path: usize,
}

impl Template {
    fn parse(operation: Operation, url: &str) -> Result<Self, &'static str> {
        let host = url.find("://").ok_or("invalid endpoint URL")? + 3;
        let path = url[host..].find('/').map_or(url.len(), |at| host + at);
        if url[..path].contains(['{', '}']) {
            return Err("the endpoint host cannot contain a placeholder");
        }
        let mut parts = Vec::new();
        let mut rest = url;
        while let Some(open) = rest.find('{') {
            let (text, tail) = rest.split_at(open);
            let (name, tail) = tail[1..]
                .split_once('}')
                .ok_or("unknown endpoint placeholder")?;
            parts.push(Part::Text(text.into()));
            parts.push(match name {
                "model" => Part::Model,
                "id" => Part::Id,
                "item" => Part::Item,
                _ => return Err("unknown endpoint placeholder"),
            });
            rest = tail;
        }
        if rest.contains('}') {
            return Err("unknown endpoint placeholder");
        }
        let end = if path == url.len() { "/" } else { "" };
        parts.push(Part::Text(format!("{rest}{end}").into()));

        let kind = operation.kind();
        let resource = collection(operation).is_some();
        // Without the ID, the vendor would act on a different resource.
        if parts.contains(&Part::Id) != resource {
            return Err(if resource {
                "this operation's endpoint must contain {id}"
            } else {
                "this operation has no {id}"
            });
        }
        let item = matches!(
            kind,
            Kind::RetrieveConversationItem | Kind::DeleteConversationItem
        );
        if parts.contains(&Part::Item) != item {
            return Err(if item {
                "this operation's endpoint must contain {item}"
            } else {
                "this operation has no {item}"
            });
        }
        let unrouted = resource && kind != Kind::RetrieveVideo
            || matches!(
                kind,
                Kind::ListModels
                    | Kind::ListFiles
                    | Kind::ListVideos
                    | Kind::ListVoices
                    | Kind::UploadFile
                    | Kind::CreateConversation
            );
        if unrouted && parts.contains(&Part::Model) {
            return Err("this operation has no {model}");
        }
        Ok(Self { parts, path })
    }

    fn expand(&self, target: &Target, path: &str) -> Option<Destination> {
        let mut url = String::new();
        for part in &self.parts {
            match part {
                Part::Text(text) => url.push_str(text),
                Part::Id => url.push_str(segment(path, collection(target.operation)?)?),
                Part::Item => url.push_str(segment(path, "/items/")?),
                Part::Model => match &target.model {
                    Some(model) => {
                        let model = match target.operation.dialect() {
                            Dialect::Gemini => model.strip_prefix("models/").unwrap_or(model),
                            _ => model,
                        };
                        for part in url::form_urlencoded::byte_serialize(model.as_bytes()) {
                            url.push_str(if part == "+" { "%20" } else { part });
                        }
                    }
                    None => url.push_str(segment(path, "/models/")?),
                },
            }
        }
        Some(Destination {
            url,
            path: self.path,
        })
    }
}

pub struct Destination {
    url: String,
    path: usize,
}

impl Destination {
    pub fn url(&self) -> &str {
        &self.url
    }

    /// The origin and the path.
    pub fn split(&self) -> (&str, &str) {
        self.url.split_at(self.path)
    }

    /// A socket that joins an existing session adds its ID to the URL that
    /// opens a new one.
    pub fn join(&mut self, path: &str) {
        let (id, action) = match RealtimeRoute::from_path(path) {
            Some(RealtimeRoute::Live { call_id: Some(id) }) => (id, ""),
            Some(RealtimeRoute::LiveSession {
                session_id: Some(id),
            }) => (id, "/attach"),
            _ => return,
        };
        self.url.truncate(self.url.trim_end_matches('/').len());
        self.url.extend(["/", id, action]);
    }
}

#[derive(Default)]
pub struct Endpoints(HashMap<Operation, [Option<Template>; 2]>);

impl Endpoints {
    /// `stream` selects the URL for streamed replies of an HTTP generation.
    pub fn insert(
        &mut self,
        operation: Operation,
        stream: bool,
        url: &str,
    ) -> Result<(), &'static str> {
        let template = Template::parse(operation, url)?;
        self.0.entry(operation).or_default()[usize::from(stream)] = Some(template);
        Ok(())
    }

    pub fn contains(&self, operation: Operation) -> bool {
        self.0.contains_key(&operation)
    }

    /// `path` is the native request path, which names the resource.
    pub fn resolve(
        &self,
        target: &Target,
        stream: impl FnOnce() -> bool,
        path: &str,
    ) -> Result<Option<Destination>, Failure> {
        let Some(forms) = self.0.get(&target.operation) else {
            return Ok(None);
        };
        let Some(template) = &forms[usize::from(stream())] else {
            return Ok(None);
        };
        template.expand(target, path).map(Some).ok_or_else(|| {
            Failure::InvalidResponse("the request lacks a value for the endpoint URL".into())
        })
    }
}
