use super::{Result, error, g, mask, o, parse};
use crate::{
    Applied,
    media::{
        files,
        form::{self, Part},
        picture::Picture,
        report_unknown,
    },
};
use gyrcora_protocol::transport::Request;

const RATIOS: [(&str, f64); 14] = [
    ("1:1", 1.0),
    ("2:3", 2.0 / 3.0),
    ("3:2", 3.0 / 2.0),
    ("3:4", 3.0 / 4.0),
    ("4:3", 4.0 / 3.0),
    ("4:5", 4.0 / 5.0),
    ("5:4", 5.0 / 4.0),
    ("9:16", 9.0 / 16.0),
    ("16:9", 16.0 / 9.0),
    ("21:9", 21.0 / 9.0),
    ("1:4", 1.0 / 4.0),
    ("4:1", 4.0),
    ("1:8", 1.0 / 8.0),
    ("8:1", 8.0),
];

/// What Gemini can do of an image request.
pub(super) struct Job {
    pub count: i64,
    pub stream: bool,
    pub background: Option<o::ImageBackground>,
    prompt: String,
    images: Vec<g::Part>,
    size: Option<(u32, u32)>,
    format: Option<g::ImageMimeType>,
}

/// The options that generation and editing share.
struct Options {
    prompt: String,
    n: Option<i64>,
    stream: Option<bool>,
    size: Option<String>,
    background: Option<o::ImageBackground>,
    format: Option<o::ImageOutputFormat>,
    animated: bool,
    svg: bool,
    /// Whether a control without an equivalent was given.
    partial_images: bool,
    compression: bool,
    moderation: bool,
    complexity: bool,
    quality: bool,
    user: bool,
}

impl Job {
    pub fn create(request: &Request, report: &Applied) -> Result<Self> {
        let body: o::CreateImageRequestBody = parse(&request.body)?;
        report_unknown(&body.rest, report);
        if body.response_format.flatten() == Some(o::ImageResponseFormat::Url) {
            return Err(no_url());
        }
        if body.style.flatten().is_some() {
            report.loss("style", "Gemini takes the style from the prompt");
        }
        Self::new(
            Options {
                prompt: body.prompt,
                n: body.n.flatten(),
                stream: body.stream.flatten(),
                size: body.size.flatten(),
                background: body.background.flatten(),
                format: body.output_format.flatten(),
                animated: body.frame_count.is_some() || body.frame_duration_ms.is_some(),
                svg: body.svg.flatten().is_some(),
                partial_images: body.partial_images.flatten().is_some_and(|n| n > 0),
                compression: body.output_compression.flatten().is_some(),
                moderation: body.moderation.flatten() == Some(o::ImageModeration::Low),
                complexity: body.complexity.flatten().is_some(),
                quality: body.quality.flatten().is_some_and(|q| {
                    !matches!(q, o::ImageQuality::Auto | o::ImageQuality::Standard)
                }),
                user: body.user.is_some() || body.safety_identifier.flatten().is_some(),
            },
            Vec::new(),
            report,
        )
    }

    pub async fn edit(request: Request, limit: usize, report: &Applied) -> Result<Self> {
        let (mut body, images, mask) = if form::is_multipart(&request) {
            decode_form(form::read(&request).await?, report)?
        } else {
            let mut body: o::EditImageJsonBody = parse(&request.body)?;
            let images = body.images.take().unwrap_or_default().into_iter();
            let images = images.map(|image| reference(image, report));
            let images = images.collect::<Result<Vec<_>>>()?;
            let mask = body.mask.take().map(|mask| reference(mask, report));
            (body, images, mask.transpose()?)
        };
        // Declared for generation only, although some clients send it here.
        if body
            .rest
            .remove("response_format")
            .is_some_and(|v| v == "url")
        {
            return Err(no_url());
        }
        report_unknown(&body.rest, report);
        if body.previous_request_id.is_some() {
            let reason = "a stored edit exists only at its upstream";
            return Err(error("previous_request_id", reason));
        }
        if body.markup.is_some() {
            return Err(error("markup", "Gemini does not take a markup layer"));
        }
        if images.is_empty() {
            return Err(error("image", "missing image to edit"));
        }
        if body.encrypted_edit_state.is_some() || body.store == Some(true) {
            report.loss("store", "Gemini does not keep the state of an edit");
        }
        if body.input_fidelity.flatten().is_some() {
            report.loss("input_fidelity", "no equivalent image option");
        }
        let mut parts: Vec<_> = images.into_iter().map(Image::part).collect();
        if let Some(mask) = mask {
            let Image::Inline(mask) = mask else {
                let reason = "a mask must be inline, its transparency is converted";
                return Err(error("mask", reason));
            };
            // The mask applies to the first image.
            parts[0].image_metadata = role(g::ImageReferenceType::BaseImage);
            let mut part = Image::Inline(mask::convert(&mask, limit)?).part();
            part.image_metadata = role(g::ImageReferenceType::Mask);
            parts.push(part);
        }
        Self::new(
            Options {
                prompt: body.prompt,
                n: body.n.flatten(),
                stream: body.stream.flatten(),
                size: body.size.flatten().map(|size| match size {
                    o::EditedImageSize::Auto => "auto".into(),
                    o::EditedImageSize::Square => "1024x1024".into(),
                    o::EditedImageSize::Landscape => "1536x1024".into(),
                    o::EditedImageSize::Portrait => "1024x1536".into(),
                    o::EditedImageSize::Custom(size) => size,
                }),
                background: body.background.flatten(),
                format: body.output_format.flatten(),
                animated: body.frame_count.is_some() || body.frame_duration_ms.is_some(),
                svg: body.svg.flatten().is_some(),
                partial_images: body.partial_images.flatten().is_some_and(|n| n > 0),
                compression: body.output_compression.flatten().is_some(),
                moderation: body.moderation.flatten() == Some(o::ImageModeration::Low),
                complexity: body.complexity.flatten().is_some(),
                quality: body
                    .quality
                    .flatten()
                    .is_some_and(|q| q != o::EditedImageQuality::Auto),
                user: body.user.is_some() || body.safety_identifier.flatten().is_some(),
            },
            parts,
            report,
        )
    }

    fn new(options: Options, images: Vec<g::Part>, report: &Applied) -> Result<Self> {
        let count = options.n.unwrap_or(1);
        if !(1..=10).contains(&count) {
            return Err(error("n", "expected 1 to 10 images"));
        }
        let format = match options.format {
            Some(o::ImageOutputFormat::Png) => Some(g::ImageMimeType::ImagePng),
            Some(o::ImageOutputFormat::Jpeg) => Some(g::ImageMimeType::ImageJpeg),
            Some(o::ImageOutputFormat::Webp) => {
                report.loss("output_format", "Gemini generates PNG or JPEG");
                None
            }
            Some(o::ImageOutputFormat::Gif | o::ImageOutputFormat::Svg) => {
                return Err(error("output_format", "Gemini generates PNG or JPEG"));
            }
            None => None,
        };
        if options.animated || options.svg {
            return Err(error("output_format", "Gemini generates still bitmaps"));
        }
        if options.partial_images {
            report.loss("partial_images", "Gemini returns only the final image");
        }
        for (given, field) in [
            (options.compression, "output_compression"),
            (options.moderation, "moderation"),
            (options.complexity, "complexity"),
            (options.quality, "quality"),
        ] {
            if given {
                report.loss(field, "no equivalent image option");
            }
        }
        if options.user {
            report.ignored("user", "Gemini has no end-user identifier");
        }
        let size = match options.size.as_deref() {
            None | Some("auto") => None,
            Some(size) => {
                let sides = size.split_once('x');
                let sides = sides.and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?)));
                let valid = sides.filter(|(width, height)| *width > 0 && *height > 0);
                Some(valid.ok_or_else(|| error("size", "expected WIDTHxHEIGHT"))?)
            }
        };
        if size.is_some() {
            let reason = "Gemini takes an aspect ratio and a size class";
            report.loss("size", reason);
        }
        Ok(Self {
            count,
            stream: options.stream.unwrap_or(false),
            background: options.background,
            prompt: options.prompt,
            images,
            size,
            format,
        })
    }

    pub fn encode(self) -> g::GenerateContentRequestBody {
        let background = self.background.map(|background| match background {
            o::ImageBackground::Transparent => g::ImageBackground::Transparent,
            o::ImageBackground::Opaque => g::ImageBackground::Opaque,
            o::ImageBackground::Auto => g::ImageBackground::Auto,
        });
        let image = g::ImageConfig {
            aspect_ratio: self.size.map(|size| ratio(size).into()),
            image_size: self.size.and_then(class).map(Into::into),
            background,
            ..
        };
        let empty = self.size.is_none() && image.background.is_none();
        let mut parts = vec![g::Part {
            text: Some(self.prompt),
            ..
        }];
        parts.extend(self.images);
        g::GenerateContentRequestBody {
            contents: vec![g::Content {
                role: Some("user".into()),
                parts: Some(parts),
                ..
            }],
            generation_config: Some(g::GenerationConfig {
                response_modalities: Some(vec![g::Modality::Image]),
                image_config: (!empty).then_some(image),
                response_format: self.format.map(|mime| g::ResponseFormatConfig {
                    image: Some(g::ImageResponseFormat {
                        mime_type: Some(mime),
                        ..
                    }),
                    ..
                }),
                ..
            }),
            ..
        }
    }
}

enum Image {
    Inline(Picture),
    Uri(String),
}

impl Image {
    fn part(self) -> g::Part {
        match self {
            Self::Inline(picture) => g::Part {
                inline_data: Some(g::Blob {
                    data: picture.base64(),
                    mime_type: picture.mime,
                    ..
                }),
                ..
            },
            Self::Uri(uri) => g::Part {
                file_data: Some(g::FileData { file_uri: uri, .. }),
                ..
            },
        }
    }
}

fn role(role: g::ImageReferenceType) -> Option<g::ImageMetadata> {
    Some(g::ImageMetadata {
        reference_type: Some(role),
        ..
    })
}

fn reference(image: o::ImageReference, report: &Applied) -> Result<Image> {
    report_unknown(&image.rest, report);
    match (image.file_id, image.image_url) {
        (Some(id), None) => Ok(Image::Uri(files::uri(files::bare(&id)))),
        (None, Some(url)) => match Picture::from_url(&url) {
            Some(picture) => picture.map(Image::Inline),
            None => {
                // Gemini fetches the image itself.
                let parsed = url::Url::parse(&url);
                let public = parsed.is_ok_and(|url| {
                    url.scheme() == "https" && url.username().is_empty() && url.password().is_none()
                });
                if !public {
                    let reason = "expected an HTTPS URL without credentials";
                    return Err(error("image_url", reason));
                }
                Ok(Image::Uri(url))
            }
        },
        _ => Err(error("image", "expected either file_id or image_url")),
    }
}

type Edit = (o::EditImageJsonBody, Vec<Image>, Option<Image>);

fn decode_form(parts: Vec<Part>, report: &Applied) -> Result<Edit> {
    let mut images = Vec::new();
    let mut mask = None;
    let mut text = Vec::new();
    for part in parts {
        match part.name.as_deref() {
            Some("image" | "image[]") => images.push(Image::Inline(Picture::from_part(&part)?)),
            Some("mask") => {
                let picture = Image::Inline(Picture::from_part(&part)?);
                if mask.replace(picture).is_some() {
                    return Err(error("mask", "duplicate form field"));
                }
            }
            // The quality of an earlier model, which only forms still accept.
            Some("quality") if part.text()? == "standard" => {
                report.ignored("quality", "standard is the default");
            }
            _ => text.push(part),
        }
    }
    let numbers = [
        "n",
        "output_compression",
        "partial_images",
        "frame_count",
        "frame_duration_ms",
    ];
    let body = form::fields(&text, &numbers, &["stream", "store"])?;
    let body = serde_json::from_value(body).map_err(|_| error("form", "invalid form fields"))?;
    Ok((body, images, mask))
}

fn no_url() -> super::ConversionError {
    error(
        "response_format",
        "generated images are returned inline, request b64_json",
    )
}

/// The supported ratio closest in proportion.
fn ratio((width, height): (u32, u32)) -> &'static str {
    let wanted = f64::from(width) / f64::from(height);
    let distance = |ratio: f64| (ratio / wanted).ln().abs();
    let closest = |a: &&(_, f64), b: &&(_, f64)| distance(a.1).total_cmp(&distance(b.1));
    RATIOS.iter().min_by(closest).map_or("1:1", |ratio| ratio.0)
}

/// Models without a choice of size reject the option, so that the default 1K
/// is left out.
fn class((width, height): (u32, u32)) -> Option<&'static str> {
    match width.max(height) {
        ..=512 => Some("512"),
        513..=1792 => None,
        1793..=2560 => Some("2K"),
        _ => Some("4K"),
    }
}
