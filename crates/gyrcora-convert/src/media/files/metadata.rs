//! File metadata in the three formats.
use super::{Result, bare, uri};
use crate::{
    Applied,
    family::{error, parse},
    media::{report_unknown, time},
};
use gyrcora_protocol::{
    Dialect::{self, Claude, Gemini},
    claude::files as c,
    gemini::files as g,
    openai::files as o,
    transport::Body,
};

const BINARY: &str = "application/octet-stream";

pub(super) enum State {
    Processing,
    Ready,
    Failed(Option<String>),
}

/// What the file APIs have in common. Times are Unix seconds.
pub(super) struct Stored {
    pub id: String,
    pub filename: Option<String>,
    pub mime: Option<String>,
    pub bytes: i64,
    pub created: i64,
    pub expires: Option<i64>,
    pub state: State,
    pub downloadable: Option<bool>,
}

impl Stored {
    pub fn parse(dialect: Dialect, body: &Body, report: &Applied) -> Result<Self> {
        match dialect {
            Claude => Self::from_claude(parse(body)?, report),
            Gemini => Self::from_gemini(parse(body)?, report),
            _ => Ok(Self::from_openai(parse(body)?, report)),
        }
    }

    pub fn from_openai(file: o::FileObject, report: &Applied) -> Self {
        if file.purpose != o::FilePurpose::UserData {
            report.loss("purpose", "only OpenAI files have a purpose");
        }
        report_unknown(&file.rest, report);
        Self {
            id: file.id,
            filename: Some(file.filename),
            mime: None,
            bytes: file.bytes,
            created: file.created_at,
            expires: file.expires_at.flatten(),
            state: match file.status {
                // OpenAI files are usable as soon as they are uploaded.
                o::FileStatus::Uploaded | o::FileStatus::Processed => State::Ready,
                o::FileStatus::Error => State::Failed(file.status_details.flatten()),
            },
            downloadable: None,
        }
    }

    pub fn from_claude(file: c::FileMetadata, report: &Applied) -> Result<Self> {
        if file.scope.is_some() {
            report.loss("scope", "only Claude files belong to a session");
        }
        report_unknown(&file.rest, report);
        Ok(Self {
            id: file.id,
            filename: Some(file.filename),
            mime: Some(file.mime_type),
            bytes: file.size_bytes,
            created: time::parse(&file.created_at)?,
            expires: expiry(file.expires_at.flatten())?,
            state: State::Ready,
            downloadable: file.downloadable,
        })
    }

    pub fn from_gemini(file: g::File, report: &Applied) -> Result<Self> {
        let missing = |field| move || error(field, "missing in the upstream file");
        if file.sha256_hash.is_some() || file.video_metadata.is_some() {
            report.loss("file.metadata", "hash and video length are Gemini-only");
        }
        report_unknown(&file.rest, report);
        let name = file.name.flatten().ok_or_else(missing("name"))?;
        let bytes = match file.size_bytes.flatten() {
            Some(g::FileSize::Integer(size)) => Some(size),
            Some(g::FileSize::String(size)) => size.parse().ok(),
            None => None,
        };
        let created = file.create_time.flatten();
        Ok(Self {
            id: bare(&name).into(),
            filename: file.display_name.flatten(),
            mime: file.mime_type.flatten(),
            bytes: bytes.ok_or_else(missing("sizeBytes"))?,
            created: time::parse(&created.ok_or_else(missing("createTime"))?)?,
            expires: expiry(file.expiration_time.flatten())?,
            state: match file.state.flatten() {
                Some(g::FileState::Processing) => State::Processing,
                Some(g::FileState::Failed) => {
                    let failure = file.error.flatten();
                    State::Failed(failure.and_then(|status| status.message.flatten()))
                }
                Some(g::FileState::Active | g::FileState::StateUnspecified) | None => State::Ready,
            },
            downloadable: Some(false),
        })
    }

    pub fn openai(self, report: &Applied) -> Result<o::FileObject> {
        if self.mime.is_some() {
            report.loss("mime_type", "OpenAI files do not state a media type");
        }
        let (status, details) = match self.state {
            State::Processing => (o::FileStatus::Uploaded, None),
            State::Ready => (o::FileStatus::Processed, None),
            State::Failed(reason) => (o::FileStatus::Error, reason),
        };
        Ok(o::FileObject {
            filename: name(self.filename, &self.id, report),
            id: self.id,
            bytes: self.bytes,
            created_at: self.created,
            object: o::FileObjectType::File,
            // The only purpose that the other file APIs serve.
            purpose: o::FilePurpose::UserData,
            status,
            status_details: details.map(Some),
            expires_at: self.expires.map(Some),
            ..
        })
    }

    pub fn claude(self, report: &Applied) -> Result<c::FileMetadata> {
        if !matches!(self.state, State::Ready) {
            report.loss("status", "Claude files have no processing state");
        }
        let filename = name(self.filename, &self.id, report);
        let mime = self.mime.unwrap_or_else(|| {
            report.defaulted("mime_type", "derived from the file name");
            mime_of(&filename).unwrap_or(BINARY).into()
        });
        Ok(c::FileMetadata {
            id: self.id,
            filename,
            mime_type: mime,
            size_bytes: self.bytes,
            created_at: time::format(self.created)?,
            expires_at: Some(self.expires.map(time::format).transpose()?),
            type_: c::FileType::File,
            downloadable: self.downloadable,
            ..
        })
    }

    pub fn gemini(self, report: &Applied) -> Result<g::File> {
        if self.downloadable.is_some() {
            report.loss("downloadable", "Gemini files do not state it");
        }
        let mime = self
            .mime
            .or_else(|| mime_of(self.filename.as_deref()?).map(Into::into));
        let (state, failure) = match self.state {
            State::Processing => (g::FileState::Processing, None),
            State::Ready => (g::FileState::Active, None),
            State::Failed(reason) => (g::FileState::Failed, reason),
        };
        Ok(g::File {
            name: Some(Some(format!("files/{}", self.id))),
            uri: Some(Some(uri(&self.id))),
            display_name: self.filename.map(Some),
            mime_type: mime.map(Some),
            size_bytes: Some(Some(g::FileSize::String(self.bytes.to_string()))),
            create_time: Some(Some(time::format(self.created)?)),
            expiration_time: self.expires.map(time::format).transpose()?.map(Some),
            state: Some(Some(state)),
            error: failure.map(|message| {
                Some(g::Status {
                    message: Some(Some(message)),
                    ..
                })
            }),
            ..
        })
    }
}

fn expiry(time: Option<String>) -> Result<Option<i64>> {
    time.as_deref().map(time::parse).transpose()
}

fn name(filename: Option<String>, id: &str, report: &Applied) -> String {
    filename.unwrap_or_else(|| {
        report.defaulted("filename", "the file has no name, using its ID");
        id.into()
    })
}

/// OpenAI identifies a file format by the name alone.
pub(super) fn mime_of(filename: &str) -> Option<&'static str> {
    let (_, extension) = filename.rsplit_once('.')?;
    Some(match extension.to_ascii_lowercase().as_str() {
        "pdf" => "application/pdf",
        "txt" | "log" => "text/plain",
        "md" => "text/markdown",
        "csv" => "text/csv",
        "html" | "htm" => "text/html",
        "json" => "application/json",
        "jsonl" => "application/jsonl",
        "xml" => "application/xml",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "ogg" => "audio/ogg",
        "flac" => "audio/flac",
        "m4a" => "audio/mp4",
        "mp4" => "video/mp4",
        "mov" => "video/quicktime",
        "webm" => "video/webm",
        _ => return None,
    })
}
