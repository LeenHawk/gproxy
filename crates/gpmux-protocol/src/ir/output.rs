use super::Media;
use serde_json::Value;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct OutputOptions {
    pub format: Option<OutputFormat>,
    pub verbosity: Option<Verbosity>,
    pub modalities: Vec<Modality>,
    pub audio: Option<AudioOptions>,
    pub image: Option<ImageOptions>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum OutputFormat {
    Text,
    Json,
    Schema {
        name: Option<String>,
        description: Option<String>,
        schema: Value,
        strict: Option<bool>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verbosity {
    Low,
    Medium,
    High,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Modality {
    Text,
    Image,
    Audio,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct AudioOptions {
    pub voices: Vec<Voice>,
    pub format: Option<String>,
    pub sample_rate: Option<u32>,
    pub language: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Voice {
    pub speaker: Option<String>,
    pub voice: String,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ImageOptions {
    pub model: Option<String>,
    pub size: Option<ImageSize>,
    pub quality: Option<String>,
    pub format: Option<String>,
    pub background: Option<ImageBackground>,
    pub mask: Option<Box<Media>>,
    pub previews: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImageSize {
    Pixels {
        width: u32,
        height: u32,
    },
    Ratio {
        ratio: Option<String>,
        scale: Option<String>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageBackground {
    Auto,
    Opaque,
    Transparent,
}
