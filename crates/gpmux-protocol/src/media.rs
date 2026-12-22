//! Shared media values for operation-specific IRs. Wire codecs own base64 and multipart framing.
use crate::transport::Body;

/// Preserve the exact media type when supplied, including codec parameters.
pub struct Media {
    pub content_type: Option<String>,
    pub source: Source,
}

pub enum Source {
    Inline(Body),
    Uri(String),
    FileId(String),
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
