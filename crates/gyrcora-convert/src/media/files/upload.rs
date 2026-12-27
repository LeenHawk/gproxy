//! Uploads. All three APIs accept the whole file in one multipart request.
use super::{Result, collection, metadata::Stored, metadata::mime_of, request};
use crate::{
    Applied, Reply,
    family::{bytes, collect, error, json_response, parse},
    media::{
        form::{self, Part, Writer},
        report_unknown,
    },
    state::Turn,
};
use bytes::Bytes;
use gyrcora_protocol::{
    Dialect::{self, Claude, Gemini},
    Operation,
    gemini::files as g,
    transport::{Body, Request},
};
use http::{HeaderValue, Method};

/// The file of an upload request, whichever provider's form it uses.
pub struct Upload {
    pub filename: Option<String>,
    pub mime: Option<String>,
    pub data: Bytes,
    /// Seconds after which the upload asks to be deleted.
    pub expires_in: Option<i64>,
}

/// Read the file of a buffered upload without consuming the request. The
/// future does not borrow it.
pub fn read_upload(
    source: Dialect,
    request: &Request,
) -> impl Future<Output = Result<Upload>> + Send + use<> {
    let request = bytes(&request.body).map(|body| Request {
        method: request.method.clone(),
        path: request.path.clone(),
        query: request.query.clone(),
        headers: request.headers.clone(),
        body: Body::Complete(body.clone()),
    });
    async move {
        let request = request?;
        let report = Applied::default();
        if source == Gemini {
            return from_gemini(request, &report).await;
        }
        from_form(form::read(&request).await?, &report)
    }
}

pub(crate) async fn upload(
    source: Operation,
    target: Operation,
    request: Request,
    turn: Turn,
) -> Result<(Request, Reply)> {
    let upload = if source.dialect() == Gemini {
        from_gemini(request, &turn.applied).await?
    } else {
        from_form(form::read(&request).await?, &turn.applied)?
    };
    let filename = upload.filename.clone();
    let mime = upload.mime.clone();
    let request = encode(target, upload, &turn.applied)?;
    let reply = Reply::new(source, move |response| async move {
        let response = collect(response, turn.limit).await?;
        let report = &turn.applied;
        let mut file = if target.dialect() == Gemini {
            let reply: g::UploadFileResponseBody = parse(&response.body)?;
            let file = reply.file.flatten();
            Stored::from_gemini(file.ok_or_else(|| error("file", "missing"))?, report)?
        } else {
            Stored::parse(target.dialect(), &response.body, report)?
        };
        file.filename = file.filename.or(filename);
        file.mime = file.mime.or(mime);
        match source.dialect() {
            Claude => json_response(response, &file.claude(report)?),
            Gemini => {
                let file = Some(Some(file.gemini(report)?));
                json_response(response, &g::UploadFileResponseBody { file, .. })
            }
            _ => json_response(response, &file.openai(report)?),
        }
    });
    Ok((request, reply))
}

/// The forms of OpenAI and Claude.
fn from_form(parts: Vec<Part>, report: &Applied) -> Result<Upload> {
    let mut file = None;
    let mut expires_in = None;
    for part in parts {
        match part.name.as_deref() {
            Some("file") if file.is_none() => file = Some(part),
            Some("file") => return Err(error("file", "duplicate form field")),
            Some("expires_in_seconds" | "expires_after[seconds]") => {
                let seconds = part.text()?.trim().parse();
                expires_in = Some(seconds.map_err(|_| error("expires", "expected seconds"))?);
            }
            // The upload time is the only anchor.
            Some("expires_after[anchor]") => {}
            Some("purpose") => {
                if part.text()? != "user_data" {
                    report.loss("purpose", "only OpenAI files have a purpose");
                }
            }
            Some(name) => report.unknown(name),
            None => return Err(error("form", "a part has no field name")),
        }
    }
    let file = file.ok_or_else(|| error("file", "missing form field"))?;
    Ok(Upload {
        filename: file.filename,
        mime: file.mime,
        data: file.data,
        expires_in,
    })
}

/// A Google upload sends the metadata and the content as two parts, or the
/// content alone.
async fn from_gemini(request: Request, report: &Applied) -> Result<Upload> {
    let header = |name: &str| request.headers.get(name).and_then(|v| v.to_str().ok());
    if form::is_multipart(&request) {
        let mut upload = from_parts(form::read(&request).await?, report)?;
        if upload.filename.is_none() {
            upload.filename = header("x-goog-upload-file-name").map(Into::into);
        }
        return Ok(upload);
    }
    let kind = form::content_type(&request);
    let query = request.query.as_deref().unwrap_or_default();
    let raw = header("x-goog-upload-protocol") == Some("raw")
        || form_urlencoded::parse(query.as_bytes())
            .any(|(name, value)| name == "uploadType" && value == "media");
    if !raw {
        return Err(error(
            "upload",
            "a resumable upload must be assembled before it is converted",
        ));
    }
    Ok(Upload {
        filename: header("x-goog-upload-file-name").map(Into::into),
        mime: (!kind.is_empty()).then(|| kind.into()),
        data: bytes(&request.body)?.clone(),
        expires_in: None,
    })
}

fn from_parts(parts: Vec<Part>, report: &Applied) -> Result<Upload> {
    let mut metadata = None;
    let mut media = None;
    for part in parts {
        let is_media = match part.name.as_deref() {
            Some(name) => name == "file",
            None => metadata.is_some(),
        };
        let slot = if is_media { &mut media } else { &mut metadata };
        if slot.replace(part).is_some() {
            return Err(error("form", "expected one metadata part and one file"));
        }
    }
    let media = media.ok_or_else(|| error("file", "missing file content"))?;
    let mut upload = Upload {
        filename: media.filename,
        mime: media.mime,
        data: media.data,
        expires_in: None,
    };
    if let Some(part) = metadata {
        let metadata: g::UploadFileMetadata = serde_json::from_slice(&part.data)
            .map_err(|_| error("file", "invalid upload metadata"))?;
        report_unknown(&metadata.rest, report);
        if let Some(file) = metadata.file.flatten() {
            if file.name.flatten().is_some() {
                report.loss("file.name", "the target assigns the ID");
            }
            report_unknown(&file.rest, report);
            upload.filename = file.display_name.flatten().or(upload.filename);
            upload.mime = file.mime_type.flatten().or(upload.mime);
        }
    }
    Ok(upload)
}

fn encode(target: Operation, upload: Upload, report: &Applied) -> Result<Request> {
    let mut form = Writer::new();
    let mut out = request(
        target.dialect(),
        Method::POST,
        collection(target.dialect()).into(),
    );
    if target.dialect() == Gemini {
        if upload.expires_in.is_some() {
            report.loss("expires", "Gemini deletes every file after 48 hours");
        }
        let named = upload.filename.as_deref().and_then(mime_of);
        let mime = upload.mime.as_deref().or(named);
        let mime = mime.ok_or_else(|| error("content-type", "the file has no media type"))?;
        let metadata = g::UploadFileMetadata {
            file: Some(Some(g::File {
                display_name: upload.filename.clone().map(Some),
                mime_type: Some(Some(mime.into())),
                ..
            })),
            ..
        };
        let metadata =
            serde_json::to_vec(&metadata).map_err(|_| error("file", "cannot encode metadata"))?;
        form.related("application/json; charset=utf-8", &metadata)?;
        form.related(mime, &upload.data)?;
        form.finish("related", &mut out)?;
        out.path = "/upload/v1beta/files".into();
        let protocol = HeaderValue::from_static("multipart");
        out.headers.insert("x-goog-upload-protocol", protocol);
        return Ok(out);
    }
    let filename = upload.filename.as_deref().unwrap_or_else(|| {
        report.defaulted("filename", "the target requires a file name");
        "file"
    });
    if target.dialect() == Claude {
        if let Some(seconds) = upload.expires_in {
            form.field("expires_in_seconds", &seconds.to_string());
        }
    } else {
        report.defaulted("purpose", "OpenAI requires a purpose, using user_data");
        form.field("purpose", "user_data");
        if let Some(seconds) = upload.expires_in {
            form.field("expires_after[anchor]", "created_at");
            form.field("expires_after[seconds]", &seconds.to_string());
        }
    }
    form.file("file", filename, upload.mime.as_deref(), &upload.data)?;
    form.finish("form-data", &mut out)?;
    Ok(out)
}
