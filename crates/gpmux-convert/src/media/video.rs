//! OpenAI video jobs as Gemini long-running operations.
//! Gemini does not return the settings of a job, so its ID carries them.
use super::{
    Result, binary, files,
    form::{self, Part},
    gemini_model, path_id,
    picture::Picture,
    report_unknown, time,
};
use crate::{
    Applied, Context, Reply,
    family::{self, collect, error, json_request, json_response, parse},
    state::Turn,
};
use base64::{
    Engine,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
};
use gpmux_protocol::{
    HttpOperation, Operation,
    gemini::video as g,
    openai::video as o,
    operation::gemini::FetchVideoOperation,
    transport::{Body, Request, Response},
};
use http::{HeaderMap, HeaderValue, Method, header};
use serde::{Deserialize, Serialize};

const PREFIX: &str = "video_";

/// What a client's video ID stands for. The ID is not signed. Decide access by
/// `operation`, the other fields only describe the job to its client.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Job {
    /// The native resource name.
    #[serde(rename = "o")]
    pub operation: String,
    #[serde(rename = "m")]
    model: String,
    #[serde(rename = "t")]
    created: i64,
    #[serde(rename = "s")]
    seconds: o::NativeVideoSeconds,
    #[serde(rename = "d")]
    size: o::NativeVideoSize,
}

impl Job {
    pub(crate) fn id(&self) -> Result<String> {
        let json = serde_json::to_vec(self).map_err(|_| error("id", "cannot encode the ID"))?;
        Ok(format!("{PREFIX}{}", URL_SAFE_NO_PAD.encode(json)))
    }

    pub(crate) fn parse(id: &str) -> Result<Self> {
        id.strip_prefix(PREFIX)
            .and_then(|id| URL_SAFE_NO_PAD.decode(id).ok())
            .and_then(|json| serde_json::from_slice::<Self>(&json).ok())
            .filter(|job| is_operation(&job.operation))
            .ok_or_else(|| error("video_id", "not a video of this API"))
    }

    fn fetch(&self) -> Request {
        let path = format!("/v1beta/{}", self.operation);
        family::request(Method::GET, path, Body::Complete(Default::default()))
    }

    fn describe(
        self,
        operation: g::VideoOperation,
        pending: o::NativeVideoStatus,
        report: &Applied,
    ) -> Result<o::NativeVideo> {
        use o::NativeVideoStatus::{Completed, Failed};
        report_unknown(&operation.rest, report);
        let failure = |code: String, message: String| {
            let error = o::NativeVideoError { code, message, .. };
            (Failed, Some(error))
        };
        let (status, failed) = if let Some(error) = operation.error {
            let code = error.code.map_or("unknown".into(), |code| code.to_string());
            failure(code, error.message.unwrap_or_default())
        } else if operation.done != Some(true) {
            (pending, None)
        } else {
            let result = operation.response.and_then(|r| r.generate_video_response);
            let result = result.ok_or_else(|| error("response", "the video is missing"))?;
            let samples = result.generated_samples.as_ref();
            if samples.is_some_and(|samples| !samples.is_empty()) {
                (Completed, None)
            } else {
                let reasons = result.rai_media_filtered_reasons.unwrap_or_default();
                failure("content_filter".into(), reasons.join("; "))
            }
        };
        report.defaulted("progress", "Gemini does not report progress");
        Ok(o::NativeVideo {
            id: self.id()?,
            created_at: self.created,
            model: self.model,
            object: o::NativeVideoObject::Video,
            progress: if status == Completed { 100 } else { 0 },
            seconds: match self.seconds {
                o::NativeVideoSeconds::Four => "4",
                o::NativeVideoSeconds::Eight => "8",
                o::NativeVideoSeconds::Twelve => "12",
            }
            .into(),
            size: self.size,
            status,
            error: failed.map(Some),
            ..
        })
    }
}

/// `models/{model}/operations/{id}` or `operations/{id}`.
fn is_operation(name: &str) -> bool {
    let parts: Vec<_> = name.split('/').collect();
    matches!(
        parts[..],
        ["operations", _] | ["models", _, "operations", _]
    ) && parts.iter().all(|part| is_plain(part))
}

fn is_plain(segment: &str) -> bool {
    let allowed = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.');
    !matches!(segment, "" | "." | "..") && segment.bytes().all(allowed)
}

pub(super) async fn create(
    source: Operation,
    request: Request,
    turn: Turn,
) -> Result<(Request, Reply)> {
    let report = &turn.applied;
    let (body, image) = if form::is_multipart(&request) {
        decode_form(form::read(&request).await?)?
    } else {
        let mut body: o::NativeCreateVideoRequestBody = parse(&request.body)?;
        let image = body.input_reference.take().map(reference).transpose()?;
        (body, image)
    };
    report_unknown(&body.rest, report);
    // The job reports its length and size, so the defaults of OpenAI are explicit.
    let seconds = body.seconds.unwrap_or_else(|| {
        report.defaulted("seconds", "OpenAI generates 4 seconds by default");
        o::NativeVideoSeconds::Four
    });
    let size = body.size.unwrap_or_else(|| {
        report.defaulted("size", "OpenAI generates 720x1280 by default");
        o::NativeVideoSize::Portrait720
    });
    let (aspect, resolution) = match size {
        o::NativeVideoSize::Portrait720 => ("9:16", Some("720p")),
        o::NativeVideoSize::Landscape720 => ("16:9", Some("720p")),
        o::NativeVideoSize::Portrait1024 | o::NativeVideoSize::Landscape1024 => {
            report.loss("size", "using the closest aspect ratio");
            let portrait = size == o::NativeVideoSize::Portrait1024;
            (if portrait { "9:16" } else { "16:9" }, None)
        }
    };
    let input = g::PredictLongRunningRequestBody {
        instances: vec![g::VideoGenerationInstance {
            prompt: Some(body.prompt),
            image: image.map(|image| g::VideoImage {
                bytes_base64_encoded: Some(image.base64()),
                mime_type: Some(image.mime),
                ..
            }),
            ..
        }],
        parameters: Some(g::VideoGenerationParameters {
            sample_count: Some(1),
            duration_seconds: Some(match seconds {
                o::NativeVideoSeconds::Four => 4,
                o::NativeVideoSeconds::Eight => 8,
                o::NativeVideoSeconds::Twelve => 12,
            }),
            aspect_ratio: Some(aspect.into()),
            resolution: resolution.map(Into::into),
            ..
        }),
        ..
    };
    let path = gemini_model(turn.model.as_deref(), "predictLongRunning")?;
    let request = json_request(path, &input)?;
    let model = turn.client_model.or(body.model).or(turn.model);
    let reply = Reply::new(source, move |response| async move {
        let response = collect(response, turn.limit).await?;
        let operation: g::VideoOperation = parse(&response.body)?;
        let name = operation.name.clone().filter(|name| is_operation(name));
        let job = Job {
            operation: name.ok_or_else(|| error("name", "unexpected operation name"))?,
            model: model.unwrap_or_default(),
            created: time::now(),
            seconds,
            size,
        };
        let mut video = job.describe(operation, o::NativeVideoStatus::Queued, &turn.applied)?;
        video.prompt = Some(input.instances.into_iter().next().and_then(|i| i.prompt));
        json_response(response, &video)
    });
    Ok((request, reply))
}

fn decode_form(parts: Vec<Part>) -> Result<(o::NativeCreateVideoRequestBody, Option<Picture>)> {
    let is_image = |part: &Part| part.name.as_deref() == Some("input_reference");
    let (images, text): (Vec<_>, Vec<_>) = parts.into_iter().partition(is_image);
    if images.len() > 1 {
        return Err(error("input_reference", "duplicate form field"));
    }
    let image = images.first().map(Picture::from_part).transpose()?;
    let body = form::fields(&text, &[], &[])?;
    let body = serde_json::from_value(body).map_err(|_| error("form", "invalid form fields"))?;
    Ok((body, image))
}

fn reference(reference: o::NativeInputReference) -> Result<Picture> {
    match reference {
        o::NativeInputReference::Url(image) => {
            Picture::from_url(&image.image_url).unwrap_or_else(|| {
                let reason = "Gemini needs the image itself, send a data URL or a form";
                Err(error("input_reference", reason))
            })
        }
        o::NativeInputReference::File(_) => {
            let reason = "Gemini does not return stored files, send the image itself";
            Err(error("input_reference", reason))
        }
    }
}

pub(super) fn retrieve(
    source: Operation,
    request: Request,
    turn: Turn,
) -> Result<(Request, Reply)> {
    let job = Job::parse(&path_id(&request.path, "videos")?)?;
    let request = job.fetch();
    let reply = Reply::new(source, move |response| async move {
        let response = collect(response, turn.limit).await?;
        let operation: g::VideoOperation = parse(&response.body)?;
        let pending = o::NativeVideoStatus::InProgress;
        json_response(response, &job.describe(operation, pending, &turn.applied)?)
    });
    Ok((request, reply))
}

/// The finished operation says where the video is. Only the file ID of that
/// address is used, so that the credential never leaves the selected target.
pub(super) async fn download<C: Context>(
    cx: &mut C,
    source: Operation,
    request: Request,
) -> std::result::Result<(Request, Reply), C::Error> {
    let turn = cx.turn();
    let query = request.query.as_deref().unwrap_or_default();
    for (name, value) in form_urlencoded::parse(query.as_bytes()) {
        if name == "variant" && value != "video" {
            return Err(error("variant", "Gemini has no preview images").into());
        }
    }
    let job = Job::parse(&path_id(&request.path, "videos")?)?;
    let fetch = FetchVideoOperation::OPERATION;
    let response = cx
        .exchange(crate::Step::Lookup("video"), fetch, job.fetch())
        .await?;
    if !response.status.is_success() {
        return Err(error("video_id", "the upstream did not return the job").into());
    }
    let video = finished(&response)?;
    let Some(uri) = video.uri else {
        // The operation contains the video, which its second reply delivers.
        let reply = Reply::new(source, move |response| async move {
            inline(collect(response, turn.limit).await?)
        });
        return Ok((job.fetch(), reply));
    };
    let id = file_id(&uri).ok_or_else(|| error("uri", "unexpected video address"))?;
    let path = format!("/v1beta/files/{}:download", family::segment(&id));
    let mut request = family::request(Method::GET, path, Body::Complete(Default::default()));
    request.query = Some("alt=media".into());
    let any = HeaderValue::from_static("*/*");
    request.headers.insert(header::ACCEPT, any);
    let reply = Reply::new(source, |response| async { Ok(binary(response)) });
    Ok((request, reply))
}

fn finished(response: &Response) -> Result<g::Video> {
    let operation: g::VideoOperation = parse(&response.body)?;
    if operation.done != Some(true) {
        return Err(error("video_id", "the video is not completed yet"));
    }
    operation
        .response
        .and_then(|response| response.generate_video_response?.generated_samples)
        .and_then(|samples| samples.into_iter().next()?.video)
        .filter(|video| video.uri.is_some() || video.encoded_video.is_some())
        .ok_or_else(|| error("video_id", "the job has no video"))
}

fn inline(mut response: Response) -> Result<Response> {
    let video = finished(&response)?;
    let data = video.encoded_video.unwrap_or_default();
    let data = STANDARD.decode(data);
    let data = data.map_err(|_| error("video", "invalid video data"))?;
    let kind = video.encoding.as_deref().unwrap_or("video/mp4");
    let kind = HeaderValue::from_str(kind).map_err(|_| error("video", "invalid media type"))?;
    response.headers = HeaderMap::from_iter([(header::CONTENT_TYPE, kind)]);
    response.body = Body::Complete(data.into());
    Ok(response)
}

/// The file of an address like `https://host/v1beta/files/{id}:download?alt=media`.
fn file_id(uri: &str) -> Option<String> {
    let url = url::Url::parse(uri).ok()?;
    if url.scheme() != "https" || !url.username().is_empty() || url.password().is_some() {
        return None;
    }
    let file = url.path().strip_prefix("/v1beta/files/")?;
    let id = file.strip_suffix(":download").unwrap_or(file);
    is_plain(id).then(|| files::bare(id).into())
}
