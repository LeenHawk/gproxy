//! Files, images, videos and custom voices.
pub mod files;
pub(crate) mod form;
mod images;
mod picture;
mod time;
pub(crate) mod video;
mod voices;

use crate::{
    Applied, Context, ConversionError, Reply,
    family::{error, pick},
};
use gyrcora_protocol::{
    Dialect::{Claude, Gemini, OpenAi},
    HttpOperation, Operation,
    OperationKind::*,
    Rest,
    operation::{gemini, openai},
    transport::{Request, Response},
};
use http::{HeaderMap, header};

type Result<T> = std::result::Result<T, ConversionError>;

pub(crate) fn select(source: Operation, supported: &[Operation]) -> Option<Operation> {
    let target = match (source.dialect(), source.kind()) {
        (
            OpenAi | Claude | Gemini,
            UploadFile | ListFiles | RetrieveFile | RetrieveFileContent | DeleteFile,
        ) => return files::select(source, supported),
        (OpenAi, CreateImage | EditImage) => gemini::GenerateContent::OPERATION,
        (OpenAi, CreateVideo) => gemini::PredictLongRunning::OPERATION,
        (OpenAi, RetrieveVideo) => gemini::FetchVideoOperation::OPERATION,
        (OpenAi, DownloadVideoContent) => gemini::DownloadVideoContent::OPERATION,
        (OpenAi, CreateVoice) => gemini::CreateVoice::OPERATION,
        (Gemini, CreateVoice) => openai::CreateVoice::OPERATION,
        _ => return None,
    };
    pick(supported, &[target])
}

pub(crate) async fn prepare<C: Context>(
    cx: &mut C,
    source: Operation,
    target: Operation,
    request: Request,
) -> std::result::Result<(Request, Reply), C::Error> {
    Ok(match source.kind() {
        UploadFile => files::upload(source, target, request, cx.turn()).await?,
        ListFiles => files::list(cx, source, target, request).await?,
        RetrieveFile => files::retrieve(source, target, request, cx.turn())?,
        RetrieveFileContent => files::content(source, target, request)?,
        DeleteFile => files::delete(source, target, request, cx.turn())?,
        CreateImage | EditImage => images::prepare(cx, source, target, request).await?,
        CreateVideo => video::create(source, request, cx.turn()).await?,
        RetrieveVideo => video::retrieve(source, request, cx.turn())?,
        DownloadVideoContent => video::download(cx, source, request).await?,
        CreateVoice => voices::create(source, request, cx.turn()).await?,
        _ => return Err(error("operation", "not a media operation").into()),
    })
}

/// Use the exact same file ID for authorization, conversion and local download.
pub fn file_path(path: &str) -> std::result::Result<String, ConversionError> {
    path_id(path, "files")
}

/// The decoded path segment after a collection such as `files`.
fn path_id(path: &str, collection: &str) -> Result<String> {
    let mut segments = path.split('/').skip_while(|part| *part != collection);
    let raw = segments.nth(1).unwrap_or_default();
    let raw = raw.strip_suffix(":download").unwrap_or(raw);
    let id = percent_encoding::percent_decode_str(raw)
        .decode_utf8()
        .map_err(|_| error("path", "the ID is not valid UTF-8"))?;
    // Dot segments survive percent encoding and would address another resource.
    if matches!(&*id, "" | "." | "..") {
        return Err(error("path", "missing or invalid ID"));
    }
    Ok(id.into_owned())
}

/// The path of a Gemini model method.
pub(crate) fn gemini_model(model: Option<&str>, method: &str) -> Result<String> {
    let model = model.ok_or_else(|| error("model", "missing model"))?;
    let name = model.strip_prefix("models/").unwrap_or(model);
    if matches!(name, "" | "." | "..") {
        return Err(error("model", "invalid Gemini model name"));
    }
    let name = crate::family::segment(name);
    Ok(format!("/v1beta/models/{name}:{method}"))
}

/// Only the description of the content itself reaches the client.
fn binary(mut response: Response) -> Response {
    let mut headers = HeaderMap::new();
    for name in [
        header::CONTENT_TYPE,
        header::CONTENT_LENGTH,
        header::CONTENT_ENCODING,
        header::CONTENT_DISPOSITION,
    ] {
        if let Some(value) = response.headers.remove(&name) {
            headers.insert(name, value);
        }
    }
    response.headers = headers;
    response
}

fn report_unknown(rest: &Rest, report: &Applied) {
    for name in rest.keys() {
        report.unknown(name);
    }
}
