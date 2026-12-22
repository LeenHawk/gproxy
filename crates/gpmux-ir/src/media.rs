//! Shared media values for operation-specific IRs. Wire codecs own base64 and multipart framing.
use bytes::Bytes;
use futures_core::Stream;
use std::pin::Pin;

/// One-shot content, independent of HTTP framing.
pub type MediaStream = Pin<Box<dyn Stream<Item = std::io::Result<Bytes>> + Send>>;

/// Preserve the exact media type when supplied, including codec parameters.
pub struct Media {
    pub content_type: Option<String>,
    pub source: Source,
}

/// Gateway identity of an immutable representation, independent of any provider.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ResourceId(pub String);

pub enum Source {
    Inline(Bytes),
    Stream(MediaStream),
    Uri(String),
    /// A native reference whose origin must be resolved in the caller's scope.
    FileId(String),
    /// A previously resolved file. Delivery may differ between targets.
    Managed(ResourceId),
}

/// Creation and polling return a job. Downloading its content is a separate HTTP call.
pub struct Job {
    pub id: String,
    pub status: JobStatus,
}

pub enum JobStatus {
    Queued,
    Running,
    Completed,
    Failed(String),
    Cancelled,
    Other(String),
}
