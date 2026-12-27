use super::{Result, error, g, o};
use crate::{
    Applied,
    family::json_response,
    media::{picture::dimensions, time},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use gyrcora_protocol::{
    gemini::count_tokens::ModalityTokenCount,
    transport::{Body, Response},
};
use http::{HeaderValue, header};

struct Image {
    data: String,
    format: Option<o::ImageOutputFormat>,
    size: Option<String>,
    /// Set on the first image of a call, so that the sum over all images is right.
    usage: Option<o::ImageUsage>,
}

/// The images of all calls of a request.
#[derive(Default)]
pub(super) struct Images(Vec<Image>);

impl Images {
    pub fn push(&mut self, reply: g::GenerateContentResponseBody, report: &Applied) -> Result<()> {
        if reply.error.is_some() {
            return Err(error("image", "the upstream reported an error"));
        }
        let blocked = reply.prompt_feedback.and_then(|f| f.block_reason);
        let mut usage = reply.usage_metadata.map(|usage| tokens(usage, report));
        let mut finish = None;
        let start = self.0.len();
        for candidate in reply.candidates.into_iter().flatten() {
            finish = finish.or(candidate.finish_reason);
            let parts = candidate.content.and_then(|content| content.parts);
            for part in parts.into_iter().flatten() {
                // Thoughts can contain drafts of the image.
                if part.thought == Some(true) {
                    continue;
                }
                let Some(blob) = part.inline_data else {
                    report.loss("text", "an image response has no text");
                    continue;
                };
                let bytes = STANDARD.decode(&blob.data);
                let bytes = bytes.map_err(|_| error("image", "invalid image data"))?;
                self.0.push(Image {
                    data: blob.data,
                    format: match blob.mime_type.as_str() {
                        "image/png" => Some(o::ImageOutputFormat::Png),
                        "image/jpeg" => Some(o::ImageOutputFormat::Jpeg),
                        "image/webp" => Some(o::ImageOutputFormat::Webp),
                        _ => return Err(error("image", "unexpected output format")),
                    },
                    size: dimensions(&bytes).map(|(width, height)| format!("{width}x{height}")),
                    usage: usage.take(),
                });
            }
        }
        if self.0.len() == start {
            let reason = match (blocked, finish) {
                (Some(reason), _) => format!("the prompt was blocked: {reason:?}"),
                (None, Some(reason)) => format!("no image was generated: {reason:?}"),
                (None, None) => "no image was generated".into(),
            };
            return Err(error("image", reason));
        }
        Ok(())
    }

    pub fn complete(self, response: Response, model: Option<String>) -> Result<Response> {
        let first = self.0.first();
        let same = |image: &Image| {
            first.is_some_and(|first| first.format == image.format && first.size == image.size)
        };
        // These fields describe every image of the response.
        let shared = first.filter(|_| self.0.iter().all(same));
        let output_format = shared.and_then(|image| image.format);
        let size = shared.and_then(|image| image.size.clone());
        let usage = self.0.iter().filter_map(|image| image.usage.clone());
        let body = o::ImagesResponse {
            created: time::now(),
            model,
            output_format,
            size: size.map(o::OutputImageSize::Custom),
            usage: usage.reduce(add),
            data: Some(
                self.0
                    .into_iter()
                    .map(|image| o::GeneratedImage {
                        b64_json: Some(image.data),
                        ..
                    })
                    .collect(),
            ),
            ..
        };
        json_response(response, &body)
    }

    /// Gemini does not stream images. The events of the final images are a
    /// complete stream, because partial images are optional.
    pub fn stream(
        self,
        mut response: Response,
        edit: bool,
        background: Option<o::ImageBackground>,
    ) -> Result<Response> {
        let mut out = String::new();
        for image in self.0 {
            let event = o::ImageCompletedEvent {
                b64_json: image.data,
                background: background.unwrap_or(o::ImageBackground::Auto),
                created_at: time::now(),
                output_format: image.format.unwrap_or(o::ImageOutputFormat::Png),
                quality: o::StreamImageQuality::Auto,
                size: image.size.unwrap_or_else(|| "auto".into()),
                usage: image.usage.unwrap_or(EMPTY),
                ..
            };
            let (name, data) = if edit {
                let event = o::ImageEditStreamEvent::Completed(event);
                ("image_edit.completed", serde_json::to_string(&event))
            } else {
                let event = o::ImageGenerationStreamEvent::Completed(event);
                ("image_generation.completed", serde_json::to_string(&event))
            };
            let data = data.map_err(|_| error("image", "cannot encode the event"))?;
            out.push_str(&format!("event: {name}\ndata: {data}\n\n"));
        }
        response.headers.clear();
        let kind = HeaderValue::from_static("text/event-stream");
        response.headers.insert(header::CONTENT_TYPE, kind);
        response.body = Body::Complete(out.into());
        Ok(response)
    }
}

const EMPTY: o::ImageUsage = o::ImageUsage {
    input_tokens: 0,
    input_tokens_details: o::ImageTokenDetails {
        image_tokens: 0,
        text_tokens: 0,
        ..
    },
    output_tokens: 0,
    total_tokens: 0,
    ..
};

fn tokens(usage: g::UsageMetadata, report: &Applied) -> o::ImageUsage {
    let sum = |counts: [Option<i64>; 2]| counts.into_iter().flatten().sum::<i64>();
    let input = sum([usage.prompt_token_count, usage.tool_use_prompt_token_count]);
    let output = sum([usage.candidates_token_count, usage.thoughts_token_count]);
    if usage.prompt_tokens_details.is_none() || usage.candidates_tokens_details.is_none() {
        report.defaulted("usage", "tokens without a modality count as text");
    }
    if usage.cached_content_token_count.is_some_and(|n| n > 0) {
        report.loss("usage.cached", "image usage does not state cached tokens");
    }
    o::ImageUsage {
        input_tokens: input,
        input_tokens_details: details(input, usage.prompt_tokens_details),
        output_tokens: output,
        output_tokens_details: Some(details(output, usage.candidates_tokens_details)),
        total_tokens: usage.total_token_count.unwrap_or(input + output),
        ..
    }
}

fn details(total: i64, counts: Option<Vec<ModalityTokenCount>>) -> o::ImageTokenDetails {
    let image = counts.into_iter().flatten();
    let image = image.filter(|count| count.modality == Some(g::Modality::Image));
    let image_tokens = image.filter_map(|count| count.token_count).sum();
    o::ImageTokenDetails {
        image_tokens,
        text_tokens: (total - image_tokens).max(0),
        ..
    }
}

fn add(mut a: o::ImageUsage, b: o::ImageUsage) -> o::ImageUsage {
    fn both(a: &mut o::ImageTokenDetails, b: o::ImageTokenDetails) {
        a.image_tokens += b.image_tokens;
        a.text_tokens += b.text_tokens;
    }
    a.input_tokens += b.input_tokens;
    a.output_tokens += b.output_tokens;
    a.total_tokens += b.total_tokens;
    both(&mut a.input_tokens_details, b.input_tokens_details);
    match (&mut a.output_tokens_details, b.output_tokens_details) {
        (Some(a), Some(b)) => both(a, b),
        (a, b) => *a = a.take().or(b),
    }
    a
}
