//! Stored files. IDs stay those of the upstream. Gemini adds the resource
//! prefix `files/`, which is not part of the ID.
mod list;
mod metadata;
mod upload;

pub(super) use list::list;
pub(super) use upload::upload;
pub use upload::{Upload, read_upload};

use super::{Result, binary, path_id};
use crate::{
    Reply,
    family::{collect, error, json_response, parse, segment},
    state::Turn,
};
use gyrcora_protocol::{
    Dialect::{self, Claude, Gemini, OpenAi},
    Operation,
    OperationKind::RetrieveFileContent,
    claude,
    claude::files as c,
    gemini::files as g,
    openai::files as o,
    transport::{Body, Request},
};
use http::{HeaderValue, Method, header};
use metadata::Stored;

pub(super) fn select(source: Operation, supported: &[Operation]) -> Option<Operation> {
    // Claude keeps the most: name, media type and expiry. Gemini deletes a file
    // after 48 hours and does not return the content of an upload.
    [Claude, OpenAi, Gemini]
        .into_iter()
        .filter(|dialect| *dialect != Gemini || source.kind() != RetrieveFileContent)
        .find_map(|dialect| {
            supported
                .iter()
                .copied()
                .find(|op| op.dialect() == dialect && op.kind() == source.kind())
        })
}

/// The address by which Gemini requests refer to a stored file.
pub(crate) fn uri(id: &str) -> String {
    format!("{URI}{}", segment(id))
}

/// The ID of a file from any of its native forms: the bare ID, a Gemini
/// resource name or a Gemini URI.
pub(crate) fn bare(reference: &str) -> &str {
    let id = reference.strip_prefix(URI).unwrap_or(reference);
    id.strip_prefix("files/").unwrap_or(id)
}

/// The media type of an upload. Clients declare `application/octet-stream` for
/// anything they do not recognize, so the name decides then.
pub fn media_type(filename: Option<&str>, declared: Option<&str>) -> Option<String> {
    let declared = declared.map(str::trim).filter(|mime| {
        let essence = mime.split(';').next().unwrap_or_default().trim();
        !essence.is_empty() && !essence.eq_ignore_ascii_case("application/octet-stream")
    });
    let named = || filename.and_then(metadata::mime_of);
    declared.or_else(named).map(Into::into)
}

pub fn encode_base64(data: &[u8]) -> String {
    crate::generation::base64::encode(data)
}

pub fn decode_base64(text: &str) -> Option<Vec<u8>> {
    crate::generation::base64::decode(text)
}

const URI: &str = "https://generativelanguage.googleapis.com/v1beta/files/";

fn collection(dialect: Dialect) -> &'static str {
    if dialect == Gemini {
        "/v1beta/files"
    } else {
        "/v1/files"
    }
}

fn request(dialect: Dialect, method: Method, path: String) -> Request {
    let mut request = crate::family::request(method, path, Body::Complete(Default::default()));
    if dialect == Claude {
        let version = HeaderValue::from_static(claude::API_VERSION);
        request.headers.insert("anthropic-version", version);
    }
    request
}

fn resource(target: Operation, method: Method, id: &str) -> Request {
    let dialect = target.dialect();
    let path = format!("{}/{}", collection(dialect), segment(id));
    request(dialect, method, path)
}

pub(super) fn retrieve(
    source: Operation,
    target: Operation,
    request: Request,
    turn: Turn,
) -> Result<(Request, Reply)> {
    let id = path_id(&request.path, "files")?;
    let request = resource(target, Method::GET, &id);
    let reply = Reply::new(source, move |response| async move {
        let response = collect(response, turn.limit).await?;
        let file = Stored::parse(target.dialect(), &response.body, &turn.applied)?;
        match source.dialect() {
            Claude => json_response(response, &file.claude(&turn.applied)?),
            Gemini => json_response(response, &file.gemini(&turn.applied)?),
            _ => json_response(response, &file.openai(&turn.applied)?),
        }
    });
    Ok((request, reply))
}

pub(super) fn content(
    source: Operation,
    target: Operation,
    request: Request,
) -> Result<(Request, Reply)> {
    let id = path_id(&request.path, "files")?;
    let mut request = resource(target, Method::GET, &id);
    request.path.push_str("/content");
    request
        .headers
        .insert(header::ACCEPT, HeaderValue::from_static("*/*"));
    let reply = Reply::new(source, |response| async { Ok(binary(response)) });
    Ok((request, reply))
}

pub(super) fn delete(
    source: Operation,
    target: Operation,
    request: Request,
    turn: Turn,
) -> Result<(Request, Reply)> {
    let id = path_id(&request.path, "files")?;
    let request = resource(target, Method::DELETE, &id);
    let reply = Reply::new(source, move |response| async move {
        let response = collect(response, turn.limit).await?;
        if target.dialect() == OpenAi {
            let result: o::DeleteFileResponseBody = parse(&response.body)?;
            if !result.deleted {
                return Err(error("deleted", "the upstream did not delete the file"));
            }
        }
        match source.dialect() {
            Claude => json_response(
                response,
                &c::DeleteFileResponseBody {
                    id,
                    type_: Some(c::DeletedFileType::FileDeleted),
                    ..
                },
            ),
            Gemini => json_response(response, &g::DeleteFileResponseBody { .. }),
            _ => json_response(
                response,
                &o::DeleteFileResponseBody {
                    id,
                    object: o::DeletedFileObject::File,
                    deleted: true,
                    ..
                },
            ),
        }
    });
    Ok((request, reply))
}
