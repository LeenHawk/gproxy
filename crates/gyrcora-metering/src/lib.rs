//! One meter per standard operation (one turn for Responses WebSocket).
//! Borrow a decoded value or observe its wire representation, once per side.
//! Authentication, retries, pricing, and persistence belong to the caller.
#![forbid(unsafe_code)]

mod audio;
mod embeddings;
mod generation;
mod images;
mod multipart;
mod operations;
mod request;
mod socket;
mod sse;
mod tools;
pub use socket::{SocketMeter, SocketRequests, SocketUnit, SocketUsage};
mod video;
pub use multipart::Multipart;
pub use sse::Sse;
pub use video::milliseconds;

use gyrcora_protocol::{Operation, OperationKind};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;
use std::{collections::BTreeMap, sync::Arc};

/// Integer quantities. Input excludes cache reads and writes, output includes
/// reasoning. Detail counters overlap their parent and must not be added again.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum Metric {
    InputTokens,
    OutputTokens,
    CacheReadTokens,
    CacheWriteTokens,
    CacheWrite5mTokens,
    CacheWrite30mTokens,
    CacheWrite1hTokens,
    CacheWrite12hTokens,
    ReasoningTokens,
    ImageInputTokens,
    ImageOutputTokens,
    VideoInputTokens,
    VideoOutputTokens,
    AudioInputTokens,
    /// Both a cache read and part of the audio input.
    CachedAudioInputTokens,
    /// Both a cache read and part of the image input.
    CachedImageInputTokens,
    AudioOutputTokens,
    ToolInputTokens,
    /// What a rerank is billed by.
    SearchUnits,
    WebSearches,
    WebFetches,
    FileSearches,
    /// Containers in which an answer ran code, each once per answer.
    CodeInterpreterSessions,
    /// Every call the vendor ran itself, also those with a metric of their own.
    /// Calls that the client answers are not among them.
    ToolCalls,
    Images,
    Videos,
    AudioCharacters,
    LiveMilliseconds,
    AudioMilliseconds,
    VideoMilliseconds,
    Requests,
    #[serde(untagged)]
    Custom(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum Completeness {
    Missing,
    Partial,
    Complete,
}

/// Hints from the effective request. Requested parameters never count as consumption.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct RequestFacts {
    pub model: Option<String>,
    #[serde(alias = "serviceTier")]
    pub service_tier: Option<String>,
    pub size: Option<String>,
    pub quality: Option<String>,
    pub count: Option<u64>,
    pub seconds: Option<u64>,
    pub dimensions: Option<u64>,
    /// Unicode scalar count of the speech input, independent of reported tokens.
    pub input_characters: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Usage {
    pub request: RequestFacts,
    pub response_model: Option<String>,
    pub actual_service_tier: Option<String>,
    pub actual_size: Option<String>,
    pub actual_quality: Option<String>,
    /// Video results are snapshots. Settle once per provider/credential/job, never per poll.
    pub video_job_id: Option<String>,
    /// Absent keys are unknown. An explicit zero is a measurement.
    pub quantities: BTreeMap<Metric, u64>,
    /// Provider evidence outside the billable metric set. Decimal amounts
    /// remain strings, so display does not round or reprice them.
    #[serde(default)]
    pub reported: BTreeMap<String, String>,
    pub completeness: Completeness,
}

/// A typed request, response or event already decoded by the protocol layer.
pub trait Observe {
    fn observe(&self, meter: &mut Meter);
}

#[derive(Clone, Copy)]
pub enum Part {
    Request,
    Response,
    Event,
}

/// Supplement the standard reading without changing the forwarded response.
pub trait Supplement: Send + Sync {
    fn read(
        &self,
        operation: Operation,
        part: Part,
        headers: &http::HeaderMap,
        root: &Value,
        usage: &mut Usage,
    );
}

pub struct Meter {
    supplement: Option<(Arc<dyn Supplement>, http::HeaderMap)>,
    operation: Operation,
    usage: Usage,
    tools: tools::Tools,
    partial: bool,
    awaiting_stop: bool,
    speech_done: bool,
}

impl Meter {
    /// Returns None when there is no reader. Never inspect such bodies.
    pub fn new(operation: Operation) -> Option<Self> {
        use OperationKind::*;
        if !matches!(
            operation.kind(),
            GenerateContent
                | CompactContent
                | CountTokens
                | CreateDecision
                | CreateInteraction
                | Rerank
                | CreateImage
                | EditImage
                | CreateSpeech
                | CreateTranscription
                | CreateTranslation
                | CreateVideo
                | RetrieveVideo
                | CreateEmbedding
                | BatchEmbedContents
        ) {
            return None;
        }
        Some(Self::empty(operation))
    }

    fn empty(operation: Operation) -> Self {
        Self {
            supplement: None,
            operation,
            usage: Usage {
                request: RequestFacts::default(),
                response_model: None,
                actual_service_tier: None,
                actual_size: None,
                actual_quality: None,
                video_job_id: None,
                quantities: BTreeMap::new(),
                reported: BTreeMap::new(),
                completeness: Completeness::Missing,
            },
            tools: Default::default(),
            partial: false,
            awaiting_stop: false,
            speech_done: false,
        }
    }

    pub fn supplement(&mut self, reader: Arc<dyn Supplement>, headers: &http::HeaderMap) {
        self.supplement = Some((reader, headers.clone()));
    }

    pub fn request(&mut self, facts: RequestFacts) {
        self.usage.request = facts;
    }

    /// The job a poll asks for, as not every vendor repeats it in the reply.
    pub fn job(&mut self, id: &str) {
        self.usage.video_job_id = Some(id.to_owned());
    }

    pub fn operation(&self) -> Operation {
        self.operation
    }

    /// A complete JSON document or a single deframed event, including WS text.
    pub fn bytes(&mut self, part: Part, bytes: &[u8]) {
        if self.supplement.is_some()
            && (matches!(part, Part::Response)
                || (matches!(part, Part::Event) && memchr::memmem::find(bytes, b"usage").is_some()))
        {
            match serde_json::from_slice(bytes) {
                Ok(value) => self.json(part, &value),
                Err(_) => self.incomplete(),
            }
            return;
        }
        let mut de = serde_json::Deserializer::from_slice(bytes);
        if self.read(part, &mut de).and_then(|()| de.end()).is_err() {
            self.incomplete();
        }
    }

    pub fn json(&mut self, part: Part, value: &Value) {
        if self.read(part, value).is_err() {
            self.incomplete();
        }
        if !matches!(part, Part::Request)
            && let Some((reader, headers)) = &self.supplement
        {
            reader.read(self.operation, part, headers, value, &mut self.usage);
        }
    }

    fn read<'de, D: Deserializer<'de>>(&mut self, part: Part, de: D) -> Result<(), D::Error> {
        if matches!(part, Part::Request) {
            self.usage.request = RequestFacts::read(self.operation, de)?;
            return Ok(());
        }
        use OperationKind::*;
        match self.operation.kind() {
            GenerateContent | CompactContent | CountTokens => self.generation(part, de),
            CreateDecision if self.operation.dialect() == gyrcora_protocol::Dialect::Gemini => {
                self.interaction(part, de, true)
            }
            CreateDecision => self.generation(part, de),
            CreateInteraction => self.interaction(part, de, false),
            Rerank => self.rerank(de),
            CreateImage | EditImage => self.image(part, de),
            CreateSpeech | CreateTranscription | CreateTranslation => self.audio(part, de),
            CreateVideo | RetrieveVideo => self.video(de),
            CreateEmbedding | BatchEmbedContents => self.embedding(de),
            _ => unreachable!(),
        }
    }

    pub fn incomplete(&mut self) {
        self.partial = true;
    }

    /// Publish once after EOF, or mark incomplete first on error/cancellation.
    pub fn finish(mut self) -> Usage {
        if self.speech_done
            && let Some(n) = self.usage.request.input_characters.take()
        {
            self.usage.quantities.insert(Metric::AudioCharacters, n);
        }
        self.count_tools();
        if let Some((reader, headers)) = &self.supplement {
            reader.read(
                self.operation,
                Part::Response,
                headers,
                &Value::Null,
                &mut self.usage,
            );
        }
        self.usage.completeness = if self.usage.quantities.is_empty() {
            Completeness::Missing
        } else if self.partial || self.awaiting_stop {
            Completeness::Partial
        } else {
            Completeness::Complete
        };
        self.usage
    }

    fn set(&mut self, key: Metric, value: Option<i64>) {
        if let Some(value) = value {
            match u64::try_from(value) {
                Ok(n) => {
                    self.usage.quantities.insert(key, n);
                }
                Err(_) => self.incomplete(),
            }
        }
    }

    fn model(&mut self, model: Option<&str>) {
        if let Some(model) = model
            && self.usage.response_model.as_deref() != Some(model)
        {
            self.usage.response_model = Some(model.to_owned());
        }
    }
}
